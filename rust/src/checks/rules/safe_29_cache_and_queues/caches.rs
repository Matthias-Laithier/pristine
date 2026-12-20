use std::borrow::Cow;

use crate::syntax::parsing::{is_async, typed_subtree_nodes};
use crate::syntax::python_calls::import_bindings_in;
use crate::syntax::python_scopes::{is_method, parameter_names};

use crate::checks::boundaries::backend::common::{
    Bindings, CACHES_CHECK_ID, CALL, DECORATED, FUNCTION, Finding, Heads, Language, LazyLock, Node, ParsedFile,
    Targets, arguments_without_comments, children, error, head, heads_for, imports_under, line_of, qualified_callee,
    sorted, text, token_set,
};
use crate::checks::boundaries::backend::decorators::{
    CACHE_BINDINGS, CACHE_DECORATORS, STATIC_OR_CLASS, decorator_target, has_decorator, literal_number, maxsize_arg,
    parameter_count,
};

static QUEUE_FACTORIES: LazyLock<Targets> =
    LazyLock::new(|| token_set("asyncio.Queue queue.Queue queue.LifoQueue queue.PriorityQueue"));
static QUEUE_TARGETS: LazyLock<Targets> =
    LazyLock::new(|| token_set("asyncio queue asyncio.Queue queue.Queue queue.LifoQueue queue.PriorityQueue"));
const ASYNC_CACHE_MESSAGE: &str =
    "@lru_cache/@cache on async def caches the single-use coroutine and crashes on the second call";
const METHOD_CACHE_MESSAGE: &str = "@lru_cache/@cache on an instance method pins self in memory forever";
const UNBOUNDED_CACHE_MESSAGE: &str =
    "unbounded cache on parameterized function can OOM; pass an explicit maxsize= or use a bounded TTL cache";
const UNBOUNDED_QUEUE_MESSAGE: &str = "unbounded queue has no backpressure and can OOM; pass a positive maxsize=";
const REDIS_KEYS_MESSAGE: &str =
    "Redis .keys() blocks the single-threaded server in production; use .scan_iter() instead";

pub fn check_cache_and_queues(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language == Language::Rust {
        return super::rust_caches::check_rust_caches(parsed);
    }
    if parsed.language != Language::Python {
        return Vec::new();
    }
    let decorated = if parsed.text.contains("cache") && parsed.text.contains('@') {
        typed_subtree_nodes(parsed.root(), &[DECORATED])
    } else {
        Vec::new()
    };
    let calls = if parsed.is_test || !parsed.text.contains("Queue") {
        Vec::new()
    } else {
        typed_subtree_nodes(parsed.root(), &[CALL])
    };
    let has_keys = !parsed.is_test && parsed.text.contains(".keys(");
    if decorated.is_empty() && calls.is_empty() && !has_keys {
        return Vec::new();
    }
    let bindings: Bindings = import_bindings_in(&parsed.text, parsed.root()).into_iter().collect();
    let mut findings = cache_findings(parsed, &bindings, &decorated);
    findings.extend(queue_findings(parsed, &calls, &bindings));
    if has_keys {
        findings.extend(redis_keys_findings(parsed, &bindings));
    }
    sorted(findings)
}

fn cache_findings(parsed: &ParsedFile, bindings: &Bindings, decorated: &[Node<'_>]) -> Vec<Finding> {
    let heads = heads_for(bindings, &CACHE_BINDINGS);
    if heads.is_empty() {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for &node in decorated {
        let Some(function) = node
            .child_by_field_name("definition")
            .filter(|node| node.kind() == FUNCTION)
        else {
            continue;
        };
        let decorators = children(node).into_iter().filter(|child| child.kind() == "decorator");
        findings.extend(decorators.filter_map(|child| cache_message(parsed, node, function, child, bindings, &heads)));
    }
    findings
}

fn cache_message(
    parsed: &ParsedFile,
    decorated: Node<'_>,
    function: Node<'_>,
    decorator: Node<'_>,
    bindings: &Bindings,
    heads: &Heads,
) -> Option<Finding> {
    let (expr, raw) = decorator_target(parsed, decorator);
    let expr = expr.filter(|_| heads.contains(head(&raw)))?;
    let qualified = qualified_callee(&raw, bindings).filter(|name| CACHE_DECORATORS.contains(name.as_str()))?;
    let message = if is_async(function) {
        ASYNC_CACHE_MESSAGE
    } else {
        let maxsize = (expr.kind() == CALL)
            .then(|| maxsize_arg(parsed, &arguments_without_comments(expr)))
            .flatten();
        cache_violation(parsed, decorated, function, &qualified, maxsize)?
    };
    Some(error(parsed, line_of(decorator), CACHES_CHECK_ID, message))
}

fn cache_violation(
    parsed: &ParsedFile,
    decorated: Node<'_>,
    function: Node<'_>,
    qualified: &str,
    maxsize: Option<Node<'_>>,
) -> Option<&'static str> {
    if is_instance_method_cache(parsed, decorated, function, qualified, maxsize) {
        return Some(METHOD_CACHE_MESSAGE);
    }
    let unbounded = qualified == "functools.cache" || maxsize.is_some_and(|node| parsed.node_text(node) == "None");
    (unbounded && parameter_count(parsed, decorated, function) >= 1).then_some(UNBOUNDED_CACHE_MESSAGE)
}

fn is_instance_method_cache(
    parsed: &ParsedFile,
    decorated: Node<'_>,
    function: Node<'_>,
    qualified: &str,
    maxsize: Option<Node<'_>>,
) -> bool {
    if !is_method(function) || has_decorator(parsed, decorated, &STATIC_OR_CLASS) {
        return false;
    }
    let self_first = parameter_names(&parsed.text, function)
        .first()
        .is_some_and(|name| name == "self");
    let deliberately_uncached =
        qualified == "functools.lru_cache" && maxsize.is_some_and(|node| literal_number(parsed, node) == Some(0.0));
    self_first && !deliberately_uncached
}

fn queue_findings(parsed: &ParsedFile, calls: &[Node<'_>], bindings: &Bindings) -> Vec<Finding> {
    let heads = heads_for(bindings, &QUEUE_TARGETS);
    if heads.is_empty() {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for &call in calls {
        let raw = call_base_callee(parsed, call);
        if heads.contains(head(&raw)) && is_unbounded_queue(parsed, call, &raw, bindings) {
            findings.push(error(parsed, line_of(call), CACHES_CHECK_ID, UNBOUNDED_QUEUE_MESSAGE));
        }
    }
    findings
}

fn is_unbounded_queue(parsed: &ParsedFile, call: Node<'_>, raw: &str, bindings: &Bindings) -> bool {
    let queue = qualified_callee(raw, bindings).is_some_and(|qualified| QUEUE_FACTORIES.contains(qualified.as_str()));
    if !queue {
        return false;
    }
    let arguments = arguments_without_comments(call);
    if crate::syntax::calls::has_unknown_argument(&arguments) {
        return false;
    }
    let Some(maxsize) = maxsize_arg(parsed, &arguments) else {
        return true;
    };
    literal_number(parsed, maxsize).is_some_and(|value| value <= 0.0)
}

fn redis_keys_findings(parsed: &ParsedFile, bindings: &Bindings) -> Vec<Finding> {
    let imported = imports_under(bindings, "redis");
    let mut findings = Vec::new();
    for call in typed_subtree_nodes(parsed.root(), &[CALL]) {
        let redis = keys_receiver(parsed, call).is_some_and(|receiver| imported || receiver.contains("redis"));
        if redis {
            findings.push(error(parsed, line_of(call), CACHES_CHECK_ID, REDIS_KEYS_MESSAGE));
        }
    }
    findings
}

fn keys_receiver(parsed: &ParsedFile, call: Node<'_>) -> Option<String> {
    let raw = call_base_callee(parsed, call);
    let receiver = raw.strip_suffix(".keys")?;
    (!arguments_without_comments(call).is_empty()).then(|| receiver.to_lowercase())
}

fn call_base_callee<'a>(parsed: &'a ParsedFile, call: Node<'_>) -> Cow<'a, str> {
    let function = call.child_by_field_name("function").and_then(|node| {
        if node.kind() == "subscript" {
            node.child_by_field_name("value")
        } else {
            Some(node)
        }
    });
    let value = text(parsed, function);
    if value.contains([' ', '\n', '\t']) {
        return Cow::Owned(value.split_whitespace().collect());
    }
    Cow::Borrowed(value)
}
