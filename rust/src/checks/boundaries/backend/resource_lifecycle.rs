use std::sync::LazyLock;

use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::reports::findings::{Finding, Severity};
use crate::syntax::line_of;
use crate::syntax::{Language, ParsedFile};

use super::common::{
    Bindings, CALL, DECORATED, FUNCTION, Names, PY_SCOPE_BREAK, callee, children, decorator_expr, finding, head,
    qualified_callee, sorted, tail,
};
use super::settings_providers::{local_settings_classes, provider_findings};

pub const CHECK_ID: &str = "SAFE-28";
const ROUTE_METHODS: &[&str] = &["get", "post", "put", "patch", "delete", "options", "head", "api_route"];
const HEAVYWEIGHT_FACTORY_LIST: &[&str] = &[
    "sqlalchemy.create_engine",
    "sqlalchemy.ext.asyncio.create_async_engine",
    "asyncpg.create_pool",
    "psycopg_pool.ConnectionPool",
    "psycopg_pool.AsyncConnectionPool",
    "pymongo.MongoClient",
    "motor.motor_asyncio.AsyncIOMotorClient",
    "redis.Redis",
    "redis.from_url",
    "redis.Redis.from_url",
    "redis.asyncio.Redis",
    "redis.asyncio.from_url",
    "redis.asyncio.Redis.from_url",
    "redis.ConnectionPool",
    "httpx.AsyncClient",
    "httpx.Client",
    "aiohttp.ClientSession",
    "requests.Session",
    "openai.OpenAI",
    "openai.AsyncOpenAI",
    "anthropic.Anthropic",
    "anthropic.AsyncAnthropic",
    "mistralai.Mistral",
    "qdrant_client.QdrantClient",
    "qdrant_client.AsyncQdrantClient",
    "boto3.Session",
    "boto3.client",
];

static HEAVYWEIGHT_FACTORIES: LazyLock<FxHashSet<&'static str>> =
    LazyLock::new(|| HEAVYWEIGHT_FACTORY_LIST.iter().copied().collect());
static HEAVYWEIGHT_PREFIXES: LazyLock<FxHashSet<&'static str>> = LazyLock::new(|| {
    let mut prefixes = FxHashSet::default();
    for &factory in HEAVYWEIGHT_FACTORY_LIST {
        for (index, _) in factory.match_indices('.') {
            prefixes.insert(&factory[..index]);
        }
        prefixes.insert(factory);
    }
    prefixes
});

fn is_exempt_path(parsed: &ParsedFile) -> bool {
    if parsed.is_test {
        return true;
    }
    if parsed.path.ends_with("__main__.py")
        && parsed.pure_path().file_name().and_then(|name| name.to_str()) == Some("__main__.py")
    {
        return true;
    }
    parsed.path.to_lowercase().contains("scripts")
        && parsed.pure_path().parent().is_some_and(|parent| {
            parent.components().any(|component| {
                component
                    .as_os_str()
                    .to_str()
                    .is_some_and(|part| part.eq_ignore_ascii_case("scripts"))
            })
        })
}

fn is_route_decorator(parsed: &ParsedFile, decorator: Node<'_>) -> bool {
    let Some(expr) = decorator_expr(decorator).filter(|expr| expr.kind() == CALL) else {
        return false;
    };
    let raw = callee(parsed, expr);
    let Some((receiver, method)) = raw.rsplit_once('.') else {
        return false;
    };
    let receiver_tail = tail(receiver).to_lowercase();
    ROUTE_METHODS.contains(&method)
        && (matches!(receiver_tail.as_str(), "app" | "router")
            || receiver_tail.ends_with("_app")
            || receiver_tail.ends_with("_router"))
}

fn is_route_function(parsed: &ParsedFile, function: Node<'_>) -> bool {
    function.parent().is_some_and(|parent| {
        parent.kind() == DECORATED
            && children(parent)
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
        if (scope.kind() == "for_statement" && scope.child_by_field_name("right") != Some(child))
            || scope.kind() == "while_statement"
        {
            in_loop = true;
        }
        child = scope;
        current = scope.parent();
    }
    (in_loop, None)
}

fn call_site_findings<'a>(parsed: &'a ParsedFile, bindings: &Bindings, local_settings: &Names<'a>) -> Vec<Finding> {
    let mut findings = Vec::new();
    for call in parsed.nodes_of(&[CALL]) {
        let raw = callee(parsed, call);
        let candidate = head(&raw);
        if !local_settings.contains(candidate)
            && !bindings
                .get(candidate)
                .is_some_and(|target| HEAVYWEIGHT_PREFIXES.contains(target.as_str()))
        {
            continue;
        }
        let qualified = qualified_callee(&raw, bindings);
        let label =
            if let Some(qualified) = qualified.filter(|qualified| HEAVYWEIGHT_FACTORIES.contains(qualified.as_str())) {
                qualified
            } else if local_settings.contains(raw.as_ref()) {
                raw.to_string()
            } else {
                continue;
            };
        let (in_loop, enclosing) = enclosing_loop_or_function(call);
        if in_loop {
            findings.push(finding(
                parsed,
                line_of(call),
                CHECK_ID,
                Severity::Error,
                format!(
                    "heavyweight resource '{label}()' constructed inside a loop; construct once outside the loop or in lifespan and reuse it"
                ),
            ));
        } else if let Some(function) = enclosing
            && is_route_function(parsed, function)
        {
            findings.push(finding(
                parsed,
                line_of(call),
                CHECK_ID,
                Severity::Error,
                format!(
                    "heavyweight resource '{label}()' constructed inside a route handler; construct once in app lifespan and inject via Depends"
                ),
            ));
        }
    }
    findings
}

fn has_call_context(parsed: &ParsedFile) -> bool {
    ["for_statement", "while_statement", DECORATED]
        .iter()
        .any(|kind| parsed.has_kind(kind))
}

pub fn check_resource_lifecycle(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language != Language::Python || is_exempt_path(parsed) {
        return Vec::new();
    }
    if !parsed.has_kind("import_statement") && !parsed.has_kind("import_from_statement") {
        return Vec::new();
    }
    let has_context = has_call_context(parsed);
    let has_settings = parsed.text.contains("Settings");
    if !has_settings && !has_context {
        return Vec::new();
    }
    let bindings = super::common::import_bindings(parsed);
    let local_settings = if has_settings && parsed.text.contains("BaseSettings") && parsed.has_kind("class_definition")
    {
        local_settings_classes(parsed, &bindings)
    } else {
        Names::default()
    };
    let mut findings = if has_context && parsed.has_kind(CALL) {
        call_site_findings(parsed, &bindings, &local_settings)
    } else {
        Vec::new()
    };
    if has_settings {
        findings.extend(provider_findings(
            parsed,
            CHECK_ID,
            &bindings,
            &local_settings,
            |function| is_route_function(parsed, function),
        ));
    }
    sorted(findings)
}
