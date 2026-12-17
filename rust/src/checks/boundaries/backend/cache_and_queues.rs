use std::borrow::Cow;
use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::is_async;
use crate::syntax::python_scopes::{is_method, parameter_names};
use crate::syntax::{Language, ParsedFile, line_of};

use super::common::{
    Bindings, CALL, DECORATED, FUNCTION, arguments_without_comments, callee, children, decorator_expr, finding, head,
    keyword_values, positional_arguments, qualified_callee, sorted, text,
};

pub const CHECK_ID: &str = "SAFE-29";
const CACHE_DECORATORS: &[&str] = &["functools.cache", "functools.lru_cache"];
const CACHE_BINDING_TARGETS: &[&str] = &["functools", "functools.cache", "functools.lru_cache"];
const CLASSMETHOD_DECORATORS: &[&str] = &["classmethod", "builtins.classmethod"];
const STATIC_OR_CLASS_DECORATORS: &[&str] = &[
    "staticmethod",
    "builtins.staticmethod",
    "classmethod",
    "builtins.classmethod",
];
const QUEUE_FACTORIES: &[&str] = &["asyncio.Queue", "queue.Queue", "queue.LifoQueue", "queue.PriorityQueue"];
const QUEUE_BINDING_TARGETS: &[&str] = &[
    "asyncio",
    "queue",
    "asyncio.Queue",
    "queue.Queue",
    "queue.LifoQueue",
    "queue.PriorityQueue",
];
const NON_PARAM_KINDS: &[&str] = &["positional_separator", "keyword_separator", "comment"];
const ASYNC_CACHE_MESSAGE: &str =
    "@lru_cache/@cache on async def caches the single-use coroutine and crashes on the second call";
const METHOD_CACHE_MESSAGE: &str = "@lru_cache/@cache on an instance method pins self in memory forever";
const UNBOUNDED_CACHE_MESSAGE: &str =
    "unbounded cache on parameterized function can OOM; pass an explicit maxsize= or use a bounded TTL cache";
const UNBOUNDED_QUEUE_MESSAGE: &str = "unbounded queue has no backpressure and can OOM; pass a positive maxsize=";
const REDIS_KEYS_MESSAGE: &str =
    "Redis .keys() blocks the single-threaded server in production; use .scan_iter() instead";

static DECIMAL_NUMBER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^[+-]?(?:[0-9](?:_?[0-9])*(?:\.(?:[0-9](?:_?[0-9])*)?)?|\.[0-9](?:_?[0-9])*)(?:[eE][+-]?[0-9](?:_?[0-9])*)?$",
    )
    .expect("valid decimal number regex")
});
static BASED_NUMBER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[+-]?0(?:[xX][0-9a-fA-F](?:_?[0-9a-fA-F])*|[oO][0-7](?:_?[0-7])*|[bB][01](?:_?[01])*)$")
        .expect("valid based number regex")
});

fn decorator_target<'a, 'tree>(parsed: &'a ParsedFile, decorator: Node<'tree>) -> (Option<Node<'tree>>, Cow<'a, str>) {
    let Some(expr) = decorator_expr(decorator) else {
        return (None, Cow::Borrowed(""));
    };
    let raw = if expr.kind() == CALL {
        callee(parsed, expr)
    } else {
        Cow::Borrowed(parsed.node_text(expr))
    };
    (Some(expr), raw)
}

fn maxsize_arg<'tree>(parsed: &ParsedFile, arguments: &[Node<'tree>]) -> Option<Node<'tree>> {
    let keywords = keyword_values(parsed, arguments);
    let mut maxsize = keywords
        .get("maxsize")
        .copied()
        .or_else(|| positional_arguments(arguments).first().copied());
    while let Some(node) = maxsize {
        if node.kind() != "parenthesized_expression" {
            return Some(node);
        }
        maxsize = node.named_child(0);
    }
    None
}

fn based_number(value: &str) -> Option<f64> {
    let (sign, unsigned) = match value.as_bytes().first() {
        Some(b'-') => (-1.0, &value[1..]),
        Some(b'+') => (1.0, &value[1..]),
        _ => (1.0, value),
    };
    let (radix, digits) = match unsigned.as_bytes().get(1) {
        Some(b'x' | b'X') => (16.0, &unsigned[2..]),
        Some(b'o' | b'O') => (8.0, &unsigned[2..]),
        Some(b'b' | b'B') => (2.0, &unsigned[2..]),
        _ => return None,
    };
    let mut result = 0.0;
    for digit in digits.chars().filter(|digit| *digit != '_') {
        result = result * radix + digit.to_digit(radix as u32)? as f64;
    }
    Some(sign * result)
}

fn literal_number(parsed: &ParsedFile, node: Node<'_>) -> Option<f64> {
    let value = parsed.node_text(node).trim();
    match value {
        "True" => return Some(1.0),
        "False" => return Some(0.0),
        _ => {}
    }
    if DECIMAL_NUMBER.is_match(value) {
        return value.replace('_', "").parse().ok();
    }
    if BASED_NUMBER.is_match(value) {
        return based_number(value);
    }
    None
}

fn has_decorator(parsed: &ParsedFile, decorated: Node<'_>, names: &[&str]) -> bool {
    children(decorated)
        .into_iter()
        .any(|child| child.kind() == "decorator" && names.contains(&decorator_target(parsed, child).1.as_ref()))
}

fn parameter_count(parsed: &ParsedFile, decorated: Node<'_>, function: Node<'_>) -> usize {
    let Some(parameters) = function.child_by_field_name("parameters") else {
        return 0;
    };
    let count = children(parameters)
        .into_iter()
        .filter(|child| !NON_PARAM_KINDS.contains(&child.kind()))
        .count();
    if has_decorator(parsed, decorated, CLASSMETHOD_DECORATORS) {
        count.saturating_sub(1)
    } else {
        count
    }
}

fn cache_violation(
    parsed: &ParsedFile,
    decorated: Node<'_>,
    function: Node<'_>,
    expr: Node<'_>,
    qualified: &str,
) -> Option<&'static str> {
    if is_async(function) {
        return Some(ASYNC_CACHE_MESSAGE);
    }
    let args = arguments_without_comments(expr);
    let maxsize = (expr.kind() == CALL).then(|| maxsize_arg(parsed, &args)).flatten();
    let instance = is_method(function)
        && !has_decorator(parsed, decorated, STATIC_OR_CLASS_DECORATORS)
        && parameter_names(&parsed.text, function)
            .first()
            .is_some_and(|name| name == "self");
    if instance
        && !(qualified == "functools.lru_cache"
            && maxsize.is_some_and(|node| literal_number(parsed, node) == Some(0.0)))
    {
        return Some(METHOD_CACHE_MESSAGE);
    }
    let unbounded = qualified == "functools.cache" || maxsize.is_some_and(|node| parsed.node_text(node) == "None");
    (unbounded && parameter_count(parsed, decorated, function) >= 1).then_some(UNBOUNDED_CACHE_MESSAGE)
}

fn function_cache_findings(
    parsed: &ParsedFile,
    decorated: Node<'_>,
    function: Node<'_>,
    bindings: &Bindings,
    heads: &FxHashSet<String>,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    for child in children(decorated) {
        if child.kind() != "decorator" {
            continue;
        }
        let (expr, raw) = decorator_target(parsed, child);
        let Some(expr) = expr else {
            continue;
        };
        if !heads.contains(head(&raw)) {
            continue;
        }
        let qualified = qualified_callee(&raw, bindings);
        if let Some(qualified) = qualified.filter(|qualified| CACHE_DECORATORS.contains(&qualified.as_str()))
            && let Some(message) = cache_violation(parsed, decorated, function, expr, &qualified)
        {
            findings.push(finding(parsed, line_of(child), CHECK_ID, Severity::Error, message));
        }
    }
    findings
}

fn call_base_callee<'a>(parsed: &'a ParsedFile, call: Node<'_>) -> Cow<'a, str> {
    let mut function = call.child_by_field_name("function");
    if let Some(node) = function.filter(|node| node.kind() == "subscript") {
        function = node.child_by_field_name("value");
    }
    let value = text(parsed, function);
    if value.contains([' ', '\n', '\t']) {
        Cow::Owned(value.split_whitespace().collect())
    } else {
        Cow::Borrowed(value)
    }
}

fn is_unbounded_queue_args(parsed: &ParsedFile, arguments: &[Node<'_>]) -> bool {
    if crate::syntax::calls::has_unknown_argument(arguments) {
        return false;
    }
    let Some(maxsize) = maxsize_arg(parsed, arguments) else {
        return true;
    };
    literal_number(parsed, maxsize).is_some_and(|value| value <= 0.0)
}

fn queue_findings(
    parsed: &ParsedFile,
    calls: &[Node<'_>],
    bindings: &Bindings,
    heads: &FxHashSet<String>,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    for &call in calls {
        let raw = call_base_callee(parsed, call);
        if !heads.contains(head(&raw)) {
            continue;
        }
        if qualified_callee(&raw, bindings).is_some_and(|qualified| QUEUE_FACTORIES.contains(&qualified.as_str()))
            && is_unbounded_queue_args(parsed, &arguments_without_comments(call))
        {
            findings.push(finding(
                parsed,
                line_of(call),
                CHECK_ID,
                Severity::Error,
                UNBOUNDED_QUEUE_MESSAGE,
            ));
        }
    }
    findings
}

fn redis_keys_findings(parsed: &ParsedFile, bindings: &Bindings) -> Vec<Finding> {
    if parsed.is_test || !parsed.text.contains(".keys(") {
        return Vec::new();
    }
    let has_redis_import = bindings
        .values()
        .any(|target| target == "redis" || target.starts_with("redis."));
    let mut findings = Vec::new();
    for call in parsed.nodes_of(&[CALL]) {
        let raw = call_base_callee(parsed, call);
        if !raw.ends_with(".keys") || arguments_without_comments(call).is_empty() {
            continue;
        }
        let receiver = raw[..raw.len() - ".keys".len()].to_lowercase();
        if has_redis_import || receiver.contains("redis") {
            findings.push(finding(
                parsed,
                line_of(call),
                CHECK_ID,
                Severity::Error,
                REDIS_KEYS_MESSAGE,
            ));
        }
    }
    findings
}

pub fn check_cache_and_queues(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language != Language::Python {
        return Vec::new();
    }
    let decorated = if parsed.text.contains("cache") {
        parsed.nodes_of(&[DECORATED])
    } else {
        Vec::new()
    };
    let calls = if !parsed.is_test && parsed.text.contains("Queue") {
        parsed.nodes_of(&[CALL])
    } else {
        Vec::new()
    };
    let has_keys = !parsed.is_test && parsed.text.contains(".keys(");
    if decorated.is_empty() && calls.is_empty() && !has_keys {
        return Vec::new();
    }
    let bindings = super::common::import_bindings(parsed);
    let mut findings = Vec::new();
    if !decorated.is_empty() {
        let heads: FxHashSet<String> = bindings
            .iter()
            .filter(|(_, target)| CACHE_BINDING_TARGETS.contains(&target.as_str()))
            .map(|(name, _)| name.clone())
            .collect();
        if !heads.is_empty() {
            for decorated in decorated {
                if let Some(function) = decorated
                    .child_by_field_name("definition")
                    .filter(|function| function.kind() == FUNCTION)
                {
                    findings.extend(function_cache_findings(parsed, decorated, function, &bindings, &heads));
                }
            }
        }
    }
    if !calls.is_empty() {
        let heads: FxHashSet<String> = bindings
            .iter()
            .filter(|(_, target)| QUEUE_BINDING_TARGETS.contains(&target.as_str()))
            .map(|(name, _)| name.clone())
            .collect();
        if !heads.is_empty() {
            findings.extend(queue_findings(parsed, &calls, &bindings, &heads));
        }
    }
    if has_keys {
        findings.extend(redis_keys_findings(parsed, &bindings));
    }
    sorted(findings)
}
