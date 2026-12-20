use crate::syntax::parsing::{owned_nodes, subtree_nodes};

use crate::checks::boundaries::backend::common::{
    CALL, DECORATED, FUNCTION, Finding, LazyLock, Names, Node, ParsedFile, SCOPE_BREAK, Targets, attribute_call,
    callee, children, decorator_expr, line_of, mentions, tail, text, token_set, unwrap_expr, warning,
};

static ROUTE_METHODS: LazyLock<Targets> =
    LazyLock::new(|| token_set("get post put patch delete options head api_route route"));
static BOUND_MARKERS: &[&str] = &[".limit(", ".fetch(", ".first(", ".one(", ".scalar(", ".slice("];
static STRICT_REPO_DIRS: LazyLock<Targets> = LazyLock::new(|| token_set("repositories dal dao"));
static REPO_DIRS: LazyLock<Targets> = LazyLock::new(|| token_set("repositories dal dao repos"));
static SOURCE_ROOTS: LazyLock<Targets> = LazyLock::new(|| token_set("src app apps packages backend server lib"));
static REPO_FILENAMES: LazyLock<Targets> = LazyLock::new(|| token_set("repository.py repositories.py repo.py"));
static SESSION_RECEIVERS: LazyLock<Targets> =
    LazyLock::new(|| token_set("session db db_session async_session sa_session"));

const UNBOUNDED_ALL_MESSAGE: &str =
    "unbounded .all() query in a route handler can OOM on large tables; add .limit() / pagination";
const REPO_COMMIT_MESSAGE: &str = "repositories should call flush() and leave commit() to the service/unit-of-work boundary so multi-step operations remain atomic";

pub fn is_repository_path(path: &str) -> bool {
    let normalized = path.replace('\\', "/").to_lowercase();
    let mut parts: Vec<&str> = normalized
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    let Some(filename) = parts.pop() else {
        return false;
    };
    if REPO_FILENAMES.contains(filename) {
        return true;
    }
    let tail_start = parts.len().saturating_sub(2);
    if let Some(root) = parts.iter().rposition(|part| SOURCE_ROOTS.contains(*part)) {
        return parts[root + 1..].iter().any(|part| REPO_DIRS.contains(*part));
    }
    parts[tail_start..].iter().any(|part| STRICT_REPO_DIRS.contains(*part))
        || parts.last().is_some_and(|part| *part == "repos")
}

fn is_route_call(parsed: &ParsedFile, expr: Node<'_>) -> bool {
    if expr.kind() != CALL {
        return false;
    }
    let raw = callee(parsed, expr);
    raw.contains('.') && ROUTE_METHODS.contains(tail(&raw))
}

fn is_unbounded_query_expr<'a>(parsed: &'a ParsedFile, expr: Option<Node<'a>>, unbounded_vars: &Names<'a>) -> bool {
    let Some(inner) = unwrap_expr(expr) else {
        return false;
    };
    let value = parsed.node_text(inner);
    if mentions(value, BOUND_MARKERS) {
        return false;
    }
    if value.contains("select(") || value.contains(".query(") {
        return true;
    }
    if inner.kind() == "identifier" {
        return unbounded_vars.contains(value);
    }
    let identifiers = subtree_nodes(inner)
        .into_iter()
        .filter(|node| node.kind() == "identifier");
    inner.kind() == CALL
        && identifiers
            .into_iter()
            .any(|node| unbounded_vars.contains(parsed.node_text(node)))
}

fn update_query_vars<'a>(parsed: &'a ParsedFile, node: Node<'a>, unbounded_vars: &mut Names<'a>) {
    let Some(left) = node
        .child_by_field_name("left")
        .filter(|left| left.kind() == "identifier")
    else {
        return;
    };
    let name = parsed.node_text(left);
    if is_unbounded_query_expr(parsed, node.child_by_field_name("right"), unbounded_vars) {
        unbounded_vars.insert(name);
    } else {
        unbounded_vars.remove(name);
    }
}

fn route_all_findings<'a>(parsed: &'a ParsedFile, body: Node<'a>, check_id: &str) -> Vec<Finding> {
    let mut unbounded_vars = Names::default();
    let mut findings = Vec::new();
    for node in owned_nodes(body, SCOPE_BREAK) {
        match node.kind() {
            "assignment" => update_query_vars(parsed, node, &mut unbounded_vars),
            CALL => findings.extend(unbounded_all_finding(parsed, node, &unbounded_vars, check_id)),
            _ => {}
        }
    }
    findings
}

fn unbounded_all_finding(
    parsed: &ParsedFile,
    call: Node<'_>,
    unbounded_vars: &Names<'_>,
    check_id: &str,
) -> Option<Finding> {
    let (function, method) = attribute_call(parsed, call)?;
    if method != "all" {
        return None;
    }
    let query = function.child_by_field_name("object");
    is_unbounded_query_expr(parsed, query, unbounded_vars)
        .then(|| warning(parsed, line_of(call), check_id, UNBOUNDED_ALL_MESSAGE))
}

pub fn unbounded_route_all_findings(parsed: &ParsedFile, check_id: &str) -> Vec<Finding> {
    let sqlalchemy = parsed.text.contains("sqlalchemy") || parsed.text.contains("sqlmodel");
    if !parsed.text.contains(".all(") || !sqlalchemy {
        return Vec::new();
    }
    let decorated = parsed.nodes_of(&[DECORATED]);
    let bodies = decorated.into_iter().filter_map(|node| route_body(parsed, node));
    bodies
        .flat_map(|body| route_all_findings(parsed, body, check_id))
        .collect()
}

fn route_body<'tree>(parsed: &ParsedFile, decorated: Node<'tree>) -> Option<Node<'tree>> {
    let function = decorated
        .child_by_field_name("definition")
        .filter(|node| node.kind() == FUNCTION)?;
    let decorators = children(decorated)
        .into_iter()
        .filter(|child| child.kind() == "decorator");
    let route = decorators
        .filter_map(decorator_expr)
        .any(|expr| is_route_call(parsed, expr));
    route.then(|| function.child_by_field_name("body")).flatten()
}

pub fn repository_commit_findings(parsed: &ParsedFile, check_id: &str) -> Vec<Finding> {
    if !parsed.text.contains(".commit(") || !is_repository_path(&parsed.path) {
        return Vec::new();
    }
    parsed
        .nodes_of(&[CALL])
        .into_iter()
        .filter_map(|call| commit_finding(parsed, call, check_id))
        .collect()
}

fn commit_finding(parsed: &ParsedFile, call: Node<'_>, check_id: &str) -> Option<Finding> {
    let (function, method) = attribute_call(parsed, call)?;
    if method != "commit" {
        return None;
    }
    let object = text(parsed, function.child_by_field_name("object"));
    SESSION_RECEIVERS
        .contains(tail(object).trim_start_matches('_'))
        .then(|| warning(parsed, line_of(call), check_id, REPO_COMMIT_MESSAGE))
}
