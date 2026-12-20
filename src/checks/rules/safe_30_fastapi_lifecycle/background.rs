use crate::syntax::parsing::owned_nodes;

use super::params::{ParamInfo, has_upload_guard, is_unbounded_upload_read, param_names};
use crate::checks::boundaries::backend::common::{
    Bindings, CALL, FASTAPI_CHECK_ID, Finding, Heads, LazyLock, Names, Node, ParsedFile, SCOPE_BREAK, Targets,
    arg_targets, callee, error, line_of, qualified_callee, tail, token_set, type_names, warning,
};

static SPECIFIC_SCOPED: LazyLock<Targets> =
    LazyLock::new(|| token_set("AsyncSession AsyncConnection AsyncClient ClientSession"));
static GENERIC_SCOPED: LazyLock<Targets> = LazyLock::new(|| token_set("Client Session Connection"));
static CLIENT_ROOTS: LazyLock<Targets> =
    LazyLock::new(|| token_set("httpx requests aiohttp openai anthropic qdrant_client redis"));
static SESSION_ROOTS: LazyLock<Targets> = LazyLock::new(|| token_set("sqlalchemy sqlmodel requests aiohttp boto3"));
static CONNECTION_ROOTS: LazyLock<Targets> =
    LazyLock::new(|| token_set("sqlalchemy asyncpg psycopg psycopg2 aiosqlite sqlite3"));

const BG_MESSAGE: &str = "passes request-scoped dependency '{name}' into BackgroundTasks (closed before the task runs); open a fresh session/client inside the task";
const UP_MESSAGE: &str =
    "unbounded '{callee}()' reads upload into memory; stream chunks or check content-length / MAX_SIZE";

struct RouteScope<'a> {
    background: Names<'a>,
    uploads: Names<'a>,
    scoped: Names<'a>,
    guarded: bool,
}

pub fn route_findings<'a, 'tree>(
    parsed: &'a ParsedFile,
    body: Node<'tree>,
    params: &[ParamInfo<'a, 'tree>],
    bindings: &Bindings,
    roots: &Heads,
) -> Vec<Finding> {
    let Some(scope) = route_scope(parsed, body, params, bindings, roots) else {
        return Vec::new();
    };
    let calls = owned_nodes(body, SCOPE_BREAK)
        .into_iter()
        .filter(|node| node.kind() == CALL);
    calls.flat_map(|call| call_findings(parsed, call, &scope)).collect()
}

fn route_scope<'a, 'tree>(
    parsed: &'a ParsedFile,
    body: Node<'tree>,
    params: &[ParamInfo<'a, 'tree>],
    bindings: &Bindings,
    roots: &Heads,
) -> Option<RouteScope<'a>> {
    let background = param_names(params, "BackgroundTasks");
    let uploads = param_names(params, "UploadFile");
    if background.is_empty() && uploads.is_empty() {
        return None;
    }
    let candidates = params
        .iter()
        .filter(|param| !param.name.is_empty() && !background.is_empty());
    let scoped: Names<'a> = candidates
        .filter(|param| is_scoped(parsed, &param.types, param.default, bindings, roots))
        .map(|param| param.name)
        .collect();
    let guarded = uploads.is_empty() || has_upload_guard(parsed, body);
    let active = !background.is_empty() && !scoped.is_empty();
    (active || !guarded).then_some(RouteScope {
        background,
        uploads,
        scoped,
        guarded,
    })
}

fn call_findings(parsed: &ParsedFile, call: Node<'_>, scope: &RouteScope<'_>) -> Vec<Finding> {
    let raw = callee(parsed, call);
    let line = line_of(call);
    let mut findings = Vec::new();
    let task = raw
        .strip_suffix(".add_task")
        .is_some_and(|receiver| scope.background.contains(receiver));
    if task {
        let targets = arg_targets(parsed, call, &["identifier"], Some(&scope.scoped));
        let messages = targets.into_iter().map(|name| BG_MESSAGE.replace("{name}", name));
        findings.extend(messages.map(|message| error(parsed, line, FASTAPI_CHECK_ID, message)));
    }
    if scope.unbounded_read(parsed, call, &raw) {
        findings.push(warning(
            parsed,
            line,
            FASTAPI_CHECK_ID,
            UP_MESSAGE.replace("{callee}", &raw),
        ));
    }
    findings
}

impl RouteScope<'_> {
    fn unbounded_read(&self, parsed: &ParsedFile, call: Node<'_>, raw: &str) -> bool {
        if self.guarded {
            return false;
        }
        let Some(receiver) = raw.strip_suffix(".read") else {
            return false;
        };
        let arguments = call.child_by_field_name("arguments");
        self.uploads.contains(receiver) && is_unbounded_upload_read(parsed, arguments)
    }
}

pub fn is_depends(parsed: &ParsedFile, node: Option<Node<'_>>, bindings: &Bindings) -> bool {
    let Some(node) = node.filter(|node| node.kind() == CALL) else {
        return false;
    };
    let raw = callee(parsed, node);
    let qualified = qualified_callee(&raw, bindings);
    tail(qualified.as_deref().unwrap_or(&raw)) == "Depends"
}

pub fn is_scoped(
    parsed: &ParsedFile,
    types: &Names<'_>,
    default: Option<Node<'_>>,
    bindings: &Bindings,
    roots: &Heads,
) -> bool {
    let depends = types.contains("Depends") || is_depends(parsed, default, bindings);
    let generic = GENERIC_SCOPED.iter().any(|name| types.contains(*name));
    types.iter().any(|name| SPECIFIC_SCOPED.contains(*name))
        || (generic && (depends || roots_hit(types, roots)))
        || (depends && default_defines_scoped(parsed, default))
}

fn roots_hit(types: &Names<'_>, roots: &Heads) -> bool {
    let families = [
        ("Client", &*CLIENT_ROOTS),
        ("Session", &*SESSION_ROOTS),
        ("Connection", &*CONNECTION_ROOTS),
    ];
    families
        .into_iter()
        .any(|(name, candidates)| types.contains(name) && candidates.iter().any(|root| roots.contains(*root)))
}

fn default_defines_scoped(parsed: &ParsedFile, default: Option<Node<'_>>) -> bool {
    let Some(arguments) = default.and_then(|default| default.child_by_field_name("arguments")) else {
        return false;
    };
    let scoped = |name: &&str| SPECIFIC_SCOPED.contains(*name) || GENERIC_SCOPED.contains(*name);
    type_names(parsed, Some(arguments)).iter().any(scoped)
}
