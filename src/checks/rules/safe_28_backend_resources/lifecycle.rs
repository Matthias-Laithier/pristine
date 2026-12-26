use std::path::Component;

use aho_corasick::AhoCorasick;

use super::providers::provider_findings;
use super::settings::settings_classes;
use crate::checks::boundaries::backend::common::{
    Bindings, CALL, DECORATED, FUNCTION, Finding, Heads, Language, LazyLock, Names, Node, PY_SCOPE_BREAK, ParsedFile,
    RESOURCES_CHECK_ID, Targets, callee, children, decorator_expr, error, line_of, prefixes, qualified_callee, sorted,
    tail, token_set,
};
use crate::syntax::python_calls::import_bindings_in;

static ROUTE_METHODS: LazyLock<Targets> =
    LazyLock::new(|| token_set("get post put patch delete options head api_route"));
static HEAVYWEIGHT_FACTORIES: LazyLock<Targets> = LazyLock::new(|| {
    token_set(
        "sqlalchemy.create_engine sqlalchemy.ext.asyncio.create_async_engine asyncpg.create_pool \
         psycopg_pool.ConnectionPool psycopg_pool.AsyncConnectionPool pymongo.MongoClient \
         motor.motor_asyncio.AsyncIOMotorClient redis.Redis redis.from_url redis.Redis.from_url \
         redis.asyncio.Redis redis.asyncio.from_url redis.asyncio.Redis.from_url redis.ConnectionPool \
         httpx.AsyncClient httpx.Client aiohttp.ClientSession requests.Session openai.OpenAI openai.AsyncOpenAI \
         anthropic.Anthropic anthropic.AsyncAnthropic mistralai.Mistral qdrant_client.QdrantClient \
         qdrant_client.AsyncQdrantClient boto3.Session boto3.client",
    )
});
static HEAVY_IMPORT_AC: LazyLock<Option<AhoCorasick>> = LazyLock::new(|| {
    AhoCorasick::new(
        "sqlalchemy asyncpg psycopg_pool pymongo motor redis httpx aiohttp requests openai anthropic mistralai qdrant_client boto3"
            .split(' '),
    )
    .ok()
});
static HEAVYWEIGHT_PREFIXES: LazyLock<Targets> =
    LazyLock::new(|| HEAVYWEIGHT_FACTORIES.iter().flat_map(|t| prefixes(t)).collect());

const LOOP_MESSAGE: &str = "heavyweight resource '{call}()' constructed inside a loop; construct once outside the loop or in lifespan and reuse it";
const ROUTE_MESSAGE: &str = "heavyweight resource '{call}()' constructed inside a route handler; construct once in app lifespan and inject via Depends";

fn triggers(parsed: &ParsedFile) -> Option<(bool, bool)> {
    if parsed.language != Language::Python || is_exempt_path(parsed) || !parsed.text.contains("import") {
        return None;
    }
    let has_settings = parsed.text.contains("Settings");
    let has_heavy = has_settings || HEAVY_IMPORT_AC.as_ref().is_none_or(|ac| ac.is_match(parsed.bytes()));
    let has_context =
        has_heavy && (parsed.text.contains("for") || parsed.text.contains("while") || parsed.text.contains('@'));
    (has_settings || has_context).then_some((has_settings, has_context))
}

pub fn check_resource_lifecycle(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language == Language::Rust {
        return super::rust::check_rust_resources(parsed);
    }
    let Some((has_settings, has_context)) = triggers(parsed) else {
        return Vec::new();
    };
    let bindings: Bindings = import_bindings_in(&parsed.text, parsed.root()).into_iter().collect();
    let classes = settings_classes(parsed, &bindings, has_settings);
    let mut findings = Vec::new();
    if has_context && parsed.text.contains('(') {
        findings.extend(call_site_findings(parsed, &bindings, &classes));
    }
    if has_settings {
        let is_route = |node: Node<'_>| is_route_function(parsed, node);
        findings.extend(provider_findings(
            parsed,
            RESOURCES_CHECK_ID,
            &bindings,
            &classes,
            is_route,
        ));
    }
    sorted(findings)
}

fn call_site_findings(parsed: &ParsedFile, bindings: &Bindings, classes: &Names<'_>) -> Vec<Finding> {
    let candidates = candidate_heads(bindings, classes);
    let mut findings = Vec::new();
    if candidates.is_empty() {
        return findings;
    }
    for call in parsed.nodes_of(&[CALL]) {
        if !candidates.contains(call_head(parsed, call)) {
            continue;
        }
        let Some(label) = heavy_label(parsed, call, bindings, classes) else {
            continue;
        };
        let Some(message) = place_message(parsed, call) else {
            continue;
        };
        findings.push(error(
            parsed,
            line_of(call),
            RESOURCES_CHECK_ID,
            message.replace("{call}", &label),
        ));
    }
    findings
}

fn candidate_heads(bindings: &Bindings, classes: &Names<'_>) -> Heads {
    let known = bindings
        .iter()
        .filter(|(_, target)| HEAVYWEIGHT_PREFIXES.contains(target.as_str()));
    let mut heads: Heads = known.map(|(name, _)| name.clone()).collect();
    heads.extend(classes.iter().map(|name| (*name).to_string()));
    heads
}

fn call_head<'a>(parsed: &'a ParsedFile, call: Node<'_>) -> &'a str {
    let Some(mut node) = call.child_by_field_name("function") else {
        return "";
    };
    while let Some(object) = node.child_by_field_name("object") {
        node = object;
    }
    parsed.node_text(node)
}

fn place_message(parsed: &ParsedFile, call: Node<'_>) -> Option<&'static str> {
    let (in_loop, enclosing) = enclosing_loop_or_function(call);
    if in_loop {
        return Some(LOOP_MESSAGE);
    }
    let route = enclosing.filter(|function| is_route_function(parsed, *function));
    route.map(|_| ROUTE_MESSAGE)
}

fn heavy_label(parsed: &ParsedFile, call: Node<'_>, bindings: &Bindings, classes: &Names<'_>) -> Option<String> {
    let raw = callee(parsed, call);
    let qualified = qualified_callee(&raw, bindings);
    match qualified.filter(|qualified| HEAVYWEIGHT_FACTORIES.contains(qualified.as_str())) {
        Some(qualified) => Some(qualified),
        None => classes.contains(raw.as_ref()).then(|| raw.to_string()),
    }
}

fn is_exempt_path(parsed: &ParsedFile) -> bool {
    let main_module = parsed.pure_path().file_name().and_then(|name| name.to_str()) == Some("__main__.py");
    if parsed.is_test || main_module {
        return true;
    }
    parsed.path.to_lowercase().contains("scripts") && in_scripts_directory(parsed)
}

fn in_scripts_directory(parsed: &ParsedFile) -> bool {
    let scripts = |part: Component<'_>| {
        part.as_os_str()
            .to_str()
            .is_some_and(|part| part.eq_ignore_ascii_case("scripts"))
    };
    let parent = parsed.pure_path().parent();
    parent.is_some_and(|parent| parent.components().any(scripts))
}

fn is_route_decorator(parsed: &ParsedFile, decorator: Node<'_>) -> bool {
    let Some(expr) = decorator_expr(decorator).filter(|expr| expr.kind() == CALL) else {
        return false;
    };
    let raw = callee(parsed, expr);
    let Some((receiver, method)) = raw.rsplit_once('.') else {
        return false;
    };
    let receiver = tail(receiver).to_lowercase();
    let named =
        matches!(receiver.as_str(), "app" | "router") || receiver.ends_with("_app") || receiver.ends_with("_router");
    named && ROUTE_METHODS.contains(method)
}

fn is_route_function(parsed: &ParsedFile, function: Node<'_>) -> bool {
    let decorated = function.parent().filter(|parent| parent.kind() == DECORATED);
    decorated.is_some_and(|parent| {
        children(parent)
            .into_iter()
            .any(|child| child.kind() == "decorator" && is_route_decorator(parsed, child))
    })
}

fn enclosing_loop_or_function(node: Node<'_>) -> (bool, Option<Node<'_>>) {
    let mut child = node;
    let mut current = node.parent();
    let mut in_loop = false;
    while let Some(scope) = current {
        if scope.kind() == FUNCTION && scope.child_by_field_name("parameters") == Some(child) {
            child = scope;
            current = scope.parent();
            continue;
        }
        if PY_SCOPE_BREAK.contains(&scope.kind()) {
            return (in_loop, (scope.kind() == FUNCTION).then_some(scope));
        }
        let for_loop = scope.kind() == "for_statement" && scope.child_by_field_name("right") != Some(child);
        in_loop |= for_loop || scope.kind() == "while_statement";
        child = scope;
        current = scope.parent();
    }
    (in_loop, None)
}
