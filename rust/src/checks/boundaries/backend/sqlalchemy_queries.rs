use tree_sitter::Node;

use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::{owned_nodes, subtree_nodes};
use crate::syntax::{ParsedFile, line_of};

use super::common::{
    CALL, DECORATED, FUNCTION, Names, SCOPE_BREAK, callee, children, finding, tail, text, unwrap_expr,
};

const ROUTE_METHODS: &[&str] = &[
    "get",
    "post",
    "put",
    "patch",
    "delete",
    "options",
    "head",
    "api_route",
    "route",
];
const BOUND_TOKENS: &[&str] = &[".limit(", ".fetch(", ".first(", ".one(", ".scalar(", ".slice("];
const STRICT_REPO_DIRS: &[&str] = &["repositories", "dal", "dao"];
const REPO_DIRS: &[&str] = &["repositories", "dal", "dao", "repos"];
const SOURCE_ROOT_DIRS: &[&str] = &["src", "app", "apps", "packages", "backend", "server", "lib"];
const REPO_FILENAMES: &[&str] = &["repository.py", "repositories.py", "repo.py"];
const SESSION_RECEIVERS: &[&str] = &["session", "db", "db_session", "async_session", "sa_session"];
const UNBOUNDED_ALL_MSG: &str =
    "unbounded .all() query in a route handler can OOM on large tables; add .limit() / pagination";
const REPO_COMMIT_MSG: &str = "repositories should call flush() and leave commit() to the service/unit-of-work boundary so multi-step operations remain atomic";

pub fn is_repository_path(path: &str) -> bool {
    let normalized = path.replace('\\', "/").to_lowercase();
    let parts: Vec<_> = normalized
        .split('/')
        .filter(|part| !part.is_empty() && *part != "." && *part != "/")
        .collect();
    let Some((filename, dirs)) = parts.split_last() else {
        return false;
    };
    if REPO_FILENAMES.contains(filename) {
        return true;
    }
    if let Some(root) = dirs.iter().rposition(|part| SOURCE_ROOT_DIRS.contains(part)) {
        return dirs[root + 1..].iter().any(|part| REPO_DIRS.contains(part));
    }
    let tail_start = dirs.len().saturating_sub(2);
    dirs[tail_start..].iter().any(|part| STRICT_REPO_DIRS.contains(part))
        || dirs.last().is_some_and(|part| *part == "repos")
}

fn route_body<'tree>(parsed: &ParsedFile, decorated: Node<'tree>) -> Option<Node<'tree>> {
    let function = decorated.child_by_field_name("definition")?;
    if function.kind() != FUNCTION {
        return None;
    }
    let body = function.child_by_field_name("body")?;
    for child in children(decorated) {
        if child.kind() != "decorator" {
            continue;
        }
        let Some(expr) = child.named_child(0).filter(|expr| expr.kind() == CALL) else {
            continue;
        };
        let raw = callee(parsed, expr);
        if raw.contains('.') && ROUTE_METHODS.contains(&tail(&raw)) {
            return Some(body);
        }
    }
    None
}

fn is_bounded_text(value: &str) -> bool {
    BOUND_TOKENS.iter().any(|token| value.contains(token))
}

fn expr_uses_unbounded_var(parsed: &ParsedFile, expr: Node<'_>, unbounded_vars: &Names<'_>) -> bool {
    !unbounded_vars.is_empty()
        && subtree_nodes(expr)
            .into_iter()
            .any(|node| node.kind() == "identifier" && unbounded_vars.contains(parsed.node_text(node)))
}

fn is_unbounded_query_expr<'a>(parsed: &'a ParsedFile, expr: Option<Node<'a>>, unbounded_vars: &Names<'a>) -> bool {
    let Some(inner) = unwrap_expr(expr) else {
        return false;
    };
    let value = parsed.node_text(inner);
    if is_bounded_text(value) {
        return false;
    }
    if value.contains("select(") || value.contains(".query(") {
        return true;
    }
    if inner.kind() == "identifier" {
        return unbounded_vars.contains(value);
    }
    inner.kind() == CALL && expr_uses_unbounded_var(parsed, inner, unbounded_vars)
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
        if node.kind() == "assignment" {
            update_query_vars(parsed, node, &mut unbounded_vars);
            continue;
        }
        if node.kind() != CALL {
            continue;
        }
        let Some(function) = node
            .child_by_field_name("function")
            .filter(|function| function.kind() == "attribute")
        else {
            continue;
        };
        if text(parsed, function.child_by_field_name("attribute")) != "all" {
            continue;
        }
        if is_unbounded_query_expr(parsed, function.child_by_field_name("object"), &unbounded_vars) {
            findings.push(finding(
                parsed,
                line_of(node),
                check_id,
                Severity::Warning,
                UNBOUNDED_ALL_MSG,
            ));
        }
    }
    findings
}

pub fn unbounded_route_all_findings(parsed: &ParsedFile, check_id: &str) -> Vec<Finding> {
    if !parsed.text.contains(".all(") || (!parsed.text.contains("sqlalchemy") && !parsed.text.contains("sqlmodel")) {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for decorated in parsed.nodes_of(&[DECORATED]) {
        if let Some(body) = route_body(parsed, decorated) {
            findings.extend(route_all_findings(parsed, body, check_id));
        }
    }
    findings
}

pub fn repository_commit_findings(parsed: &ParsedFile, check_id: &str) -> Vec<Finding> {
    if !parsed.text.contains(".commit(") || !is_repository_path(&parsed.path) {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for call in parsed.nodes_of(&[CALL]) {
        let Some(function) = call
            .child_by_field_name("function")
            .filter(|function| function.kind() == "attribute")
        else {
            continue;
        };
        if text(parsed, function.child_by_field_name("attribute")) != "commit" {
            continue;
        }
        let object = text(parsed, function.child_by_field_name("object"));
        if SESSION_RECEIVERS.contains(&tail(object).trim_start_matches('_')) {
            findings.push(finding(
                parsed,
                line_of(call),
                check_id,
                Severity::Warning,
                REPO_COMMIT_MSG,
            ));
        }
    }
    findings
}
