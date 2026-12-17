use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::{owned_nodes, subtree_nodes};
use crate::syntax::python_strings::is_constant_string;
use crate::syntax::{Language, ParsedFile, line_of};

use super::common::{
    Bindings, CALL, DECORATED, FUNCTION, Names, SCOPE_BREAK, callee, children, finding, head, keyword_values,
    positional_arguments, qualified_callee, sorted, string_content, tail, text, type_names,
};
use super::fastapi_lifespan::{arg_targets, lifespan_findings};
use super::fastapi_orm::{ORM_RETURN_TOKENS, orm_return_findings};
use super::fastapi_routes::{
    LEGACY_PARAM_FUNCS, ParamInfo, depends_helper_findings, has_upload_guard, http_exception_findings,
    is_unbounded_upload_read, legacy_param_findings, no_content_return_findings, parameter_info,
};

pub const CHECK_ID: &str = "SAFE-30";
const ROUTE_METHODS: &[&str] = &["get", "post", "put", "patch", "delete", "options", "head", "api_route"];
const SPECIFIC_SCOPED: &[&str] = &["AsyncSession", "AsyncConnection", "AsyncClient", "ClientSession"];
const ALL_SCOPED: &[&str] = &[
    "AsyncSession",
    "AsyncConnection",
    "AsyncClient",
    "ClientSession",
    "Client",
    "Session",
    "Connection",
];
const EV_MSG: &str =
    "deprecated '@on_event' hook (silently ignored when lifespan is set); use an '@asynccontextmanager' lifespan";
const CORS_MSG: &str =
    "CORSMiddleware sets allow_credentials=True with wildcard allow_origins '*'; list explicit origins";
const BG_MSG: &str = "passes request-scoped dependency '{name}' into BackgroundTasks (closed before the task runs); open a fresh session/client inside the task";
const UP_MSG: &str =
    "unbounded '{callee}()' reads upload into memory; stream chunks or check content-length / MAX_SIZE";

fn generic_scoped_roots(name: &str) -> &'static [&'static str] {
    match name {
        "Client" => &[
            "httpx",
            "requests",
            "aiohttp",
            "openai",
            "anthropic",
            "qdrant_client",
            "redis",
        ],
        "Session" => &["sqlalchemy", "sqlmodel", "requests", "aiohttp", "boto3"],
        "Connection" => &["sqlalchemy", "asyncpg", "psycopg", "psycopg2", "aiosqlite", "sqlite3"],
        _ => &[],
    }
}

fn is_depends(parsed: &ParsedFile, node: Option<Node<'_>>, bindings: &Bindings) -> bool {
    let Some(node) = node.filter(|node| node.kind() == CALL) else {
        return false;
    };
    let raw = callee(parsed, node);
    tail(&raw) == "Depends" || qualified_callee(&raw, bindings).is_some_and(|qualified| tail(&qualified) == "Depends")
}

fn is_scoped(
    parsed: &ParsedFile,
    types: &Names<'_>,
    default: Option<Node<'_>>,
    bindings: &Bindings,
    roots: &FxHashSet<String>,
) -> bool {
    if types.iter().any(|name| SPECIFIC_SCOPED.contains(name)) {
        return true;
    }
    let has_dependency = types.contains("Depends") || is_depends(parsed, default, bindings);
    let generic_hit = ["Client", "Session", "Connection"]
        .iter()
        .any(|name| types.contains(name));
    if generic_hit
        && (has_dependency
            || ["Client", "Session", "Connection"].iter().any(|name| {
                types.contains(name) && generic_scoped_roots(name).iter().any(|root| roots.contains(*root))
            }))
    {
        return true;
    }
    is_depends(parsed, default, bindings)
        && default.is_some_and(|default| {
            type_names(parsed, default.child_by_field_name("arguments"))
                .iter()
                .any(|name| ALL_SCOPED.contains(name))
        })
}

fn route_findings<'a, 'tree>(
    parsed: &'a ParsedFile,
    body: Node<'tree>,
    params: &[ParamInfo<'a, 'tree>],
    bindings: &Bindings,
    roots: &FxHashSet<String>,
) -> Vec<Finding> {
    let background: Names<'a> = params
        .iter()
        .filter(|param| !param.name.is_empty() && param.types.contains("BackgroundTasks"))
        .map(|param| param.name)
        .collect();
    let uploads: Names<'a> = params
        .iter()
        .filter(|param| !param.name.is_empty() && param.types.contains("UploadFile"))
        .map(|param| param.name)
        .collect();
    if background.is_empty() && uploads.is_empty() {
        return Vec::new();
    }
    let scoped: Names<'a> = if background.is_empty() {
        Names::default()
    } else {
        params
            .iter()
            .filter(|param| !param.name.is_empty() && is_scoped(parsed, &param.types, param.default, bindings, roots))
            .map(|param| param.name)
            .collect()
    };
    let guarded = if uploads.is_empty() {
        true
    } else {
        has_upload_guard(parsed, body)
    };
    if !(!background.is_empty() && !scoped.is_empty()) && guarded {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for node in owned_nodes(body, SCOPE_BREAK) {
        if node.kind() != CALL {
            continue;
        }
        let raw = callee(parsed, node);
        let is_background = !background.is_empty()
            && !scoped.is_empty()
            && raw.ends_with(".add_task")
            && raw
                .strip_suffix(".add_task")
                .is_some_and(|receiver| background.contains(receiver));
        if is_background {
            for name in arg_targets(parsed, node, &["identifier"], Some(&scoped)) {
                findings.push(finding(
                    parsed,
                    line_of(node),
                    CHECK_ID,
                    Severity::Error,
                    BG_MSG.replace("{name}", name),
                ));
            }
        }
        let is_upload = !guarded
            && raw.ends_with(".read")
            && raw
                .strip_suffix(".read")
                .is_some_and(|receiver| uploads.contains(receiver));
        if is_upload && is_unbounded_upload_read(parsed, node.child_by_field_name("arguments")) {
            findings.push(finding(
                parsed,
                line_of(node),
                CHECK_ID,
                Severity::Warning,
                UP_MSG.replace("{callee}", &raw),
            ));
        }
    }
    findings
}

fn is_star(parsed: &ParsedFile, node: Node<'_>) -> bool {
    node.kind() == "string" && is_constant_string(node) && string_content(parsed, node) == "*"
}

fn cors_and_events(parsed: &ParsedFile, bindings: &Bindings, has_events: bool, has_cors: bool) -> Vec<Finding> {
    let mut findings = Vec::new();
    let has_fastapi = has_events
        && bindings
            .values()
            .any(|target| target == "fastapi" || target.starts_with("fastapi."));
    if has_fastapi {
        for decorator in parsed.nodes_of(&["decorator"]) {
            let Some(expr) = decorator.named_child(0).filter(|expr| expr.kind() == CALL) else {
                continue;
            };
            let raw = callee(parsed, expr);
            if raw.contains('.') && tail(&raw) == "on_event" {
                findings.push(finding(parsed, line_of(decorator), CHECK_ID, Severity::Error, EV_MSG));
            }
        }
    }
    if has_cors {
        for call in parsed.nodes_of(&[CALL]) {
            let Some(function) = call.child_by_field_name("function") else {
                continue;
            };
            let Some(arguments) = call.child_by_field_name("arguments") else {
                continue;
            };
            if function.kind() != "attribute"
                || text(parsed, function.child_by_field_name("attribute")) != "add_middleware"
            {
                continue;
            }
            let args = children(arguments);
            let keywords = keyword_values(parsed, &args);
            let positional = positional_arguments(&args);
            let middleware = positional
                .first()
                .copied()
                .or_else(|| keywords.get("middleware_class").copied())
                .map(|node| parsed.node_text(node))
                .unwrap_or("");
            let credentials = keywords.get("allow_credentials").copied();
            let origins = keywords.get("allow_origins").copied();
            let qualified = qualified_callee(middleware, bindings);
            let target = qualified.as_deref().unwrap_or(middleware);
            let has_star =
                origins.is_some_and(|origins| subtree_nodes(origins).into_iter().any(|node| is_star(parsed, node)));
            if tail(target) == "CORSMiddleware"
                && credentials.is_some_and(|credentials| credentials.kind() == "true")
                && has_star
            {
                findings.push(finding(parsed, line_of(call), CHECK_ID, Severity::Error, CORS_MSG));
            }
        }
    }
    findings
}

fn function_findings<'a, 'tree>(
    parsed: &'a ParsedFile,
    decorated: Node<'tree>,
    bindings: &Bindings,
    roots: &FxHashSet<String>,
    route_ids: &mut FxHashSet<usize>,
) -> Vec<Finding> {
    let Some(function) = decorated.child_by_field_name("definition") else {
        return Vec::new();
    };
    if function.kind() != FUNCTION {
        return Vec::new();
    }
    let Some(body) = function.child_by_field_name("body") else {
        return Vec::new();
    };
    let mut route_decorators = Vec::new();
    let mut context_names = FxHashSet::default();
    for expr in children(decorated)
        .into_iter()
        .filter(|child| child.kind() == "decorator")
        .filter_map(|child| child.named_child(0))
    {
        let raw = if expr.kind() == CALL {
            callee(parsed, expr)
        } else {
            std::borrow::Cow::Borrowed(parsed.node_text(expr))
        };
        if expr.kind() == CALL && raw.contains('.') && ROUTE_METHODS.contains(&tail(&raw)) {
            route_decorators.push(expr);
        }
        context_names.insert(tail(&raw).to_string());
        if let Some(qualified) = qualified_callee(&raw, bindings) {
            context_names.insert(qualified);
        }
    }
    let is_context =
        context_names.contains("asynccontextmanager") || context_names.contains("contextlib.asynccontextmanager");
    if route_decorators.is_empty() && !is_context {
        return Vec::new();
    }
    let params = parameter_info(parsed, function);
    let mut findings = Vec::new();
    if !route_decorators.is_empty() {
        route_ids.insert(function.start_byte());
        findings.extend(route_findings(parsed, body, &params, bindings, roots));
        findings.extend(http_exception_findings(parsed, body));
        findings.extend(legacy_param_findings(parsed, &params, bindings));
        findings.extend(orm_return_findings(parsed, function, body, &route_decorators, &params));
        findings.extend(no_content_return_findings(parsed, body, &route_decorators));
    }
    if is_context
        && (parsed.function_name(function) == "lifespan" || params.iter().any(|param| param.types.contains("FastAPI")))
    {
        findings.extend(lifespan_findings(parsed, body, bindings));
    }
    findings
}

pub fn check_fastapi_lifecycle(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language != Language::Python || parsed.is_test {
        return Vec::new();
    }
    let has_background = parsed.text.contains("BackgroundTasks") && parsed.text.contains("add_task");
    let has_upload = parsed.text.contains("UploadFile") && parsed.text.contains("read");
    let has_events = parsed.text.contains("on_event") && parsed.text.contains("fastapi");
    let has_cors = parsed.text.contains("add_middleware")
        && parsed.text.contains("CORSMiddleware")
        && parsed.text.contains("allow_credentials")
        && parsed.text.contains('*');
    let has_lifespan = parsed.text.contains("asynccontextmanager")
        && parsed.text.contains("yield")
        && (parsed.text.contains("lifespan") || parsed.text.contains("FastAPI"));
    let has_legacy =
        parsed.text.contains("fastapi") && LEGACY_PARAM_FUNCS.iter().any(|token| parsed.text.contains(token));
    let has_route_extra = (parsed.text.contains("HTTPException") && parsed.text.contains("except"))
        || (parsed.text.contains("204") && parsed.text.contains("return"))
        || (parsed.text.contains("sqlalchemy")
            && parsed.text.contains("return")
            && ORM_RETURN_TOKENS.iter().any(|token| parsed.text.contains(token)));
    if !(has_background || has_upload || has_events || has_cors || has_lifespan || has_legacy || has_route_extra) {
        return Vec::new();
    }
    let bindings = super::common::import_bindings(parsed);
    let mut route_ids = FxHashSet::default();
    let mut findings = cors_and_events(parsed, &bindings, has_events, has_cors);
    if (has_background || has_upload || has_lifespan || has_legacy || has_route_extra) && parsed.has_kind(DECORATED) {
        let roots: FxHashSet<String> = if has_background {
            bindings.values().map(|target| head(target).to_string()).collect()
        } else {
            FxHashSet::default()
        };
        for decorated in parsed.nodes_of(&[DECORATED]) {
            findings.extend(function_findings(parsed, decorated, &bindings, &roots, &mut route_ids));
        }
    }
    if has_legacy {
        findings.extend(depends_helper_findings(parsed, &bindings, &route_ids));
    }
    sorted(findings)
}
