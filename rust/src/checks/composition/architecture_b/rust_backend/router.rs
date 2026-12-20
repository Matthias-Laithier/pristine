use std::collections::{BTreeMap, BTreeSet};

use tree_sitter::Node;

use crate::reports::outcomes::{BackendRoute, RustBackendFacts as RustFacts};

const CHECK_ID: &str = "DEP-14";
type Checked = BTreeSet<String>;
type RustFactsMap = BTreeMap<String, RustFacts>;
use super::bindings::{fresh_binding_key, resolve_var_origin, root_receiver};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::ParsedFile;

pub(super) type BranchPath = Vec<(usize, usize)>;

fn call_name(parsed: &ParsedFile, call: Node<'_>) -> Option<String> {
    let function = call.child_by_field_name("function")?;
    if function.kind() == "field_expression" {
        return parsed
            .text_of(function.child_by_field_name("field"))
            .map(str::to_string);
    }
    Some(
        parsed
            .node_text(function)
            .chars()
            .filter(|character| !character.is_whitespace())
            .collect(),
    )
}

fn enclosing_router_step<'a>(parsed: &ParsedFile, node: Node<'a>) -> Option<Node<'a>> {
    let parent = node.parent()?;
    if parent.kind() == "arguments" {
        let call = parent.parent().filter(|n| n.kind() == "call_expression")?;
        return matches!(call_name(parsed, call).as_deref(), Some("nest" | "merge" | "service")).then_some(call);
    }
    let is_receiver =
        parent.kind() == "field_expression" && parent.child_by_field_name("value").map(|v| v.id()) == Some(node.id());
    is_receiver
        .then(|| parent.parent().filter(|n| n.kind() == "call_expression"))
        .flatten()
}

fn outermost_router_call<'a>(parsed: &ParsedFile, mut node: Node<'a>) -> Node<'a> {
    while let Some(next) = enclosing_router_step(parsed, node) {
        node = next;
    }
    node
}

fn enclosing_scope_id(node: Node<'_>) -> usize {
    std::iter::successors(node.parent(), |current| current.parent())
        .find(|current| matches!(current.kind(), "function_item" | "closure_expression"))
        .map_or(0, |scope| scope.start_byte())
}

pub(super) fn router_key(parsed: &ParsedFile, call: Node<'_>) -> Option<String> {
    let outer = outermost_router_call(parsed, call);
    let root = root_receiver(outer);
    if root.kind() == "identifier" {
        return resolve_var_origin(parsed, outer, parsed.node_text(root));
    }
    if let Some(key) = fresh_binding_key(outer) {
        return Some(key);
    }
    Some(format!("chain:{}:{}", enclosing_scope_id(outer), root.start_byte()))
}

fn if_arm(parent: Node<'_>, child: Node<'_>) -> Option<usize> {
    if parent.child_by_field_name("consequence").map(|n| n.id()) == Some(child.id()) {
        return Some(0);
    }
    (parent.child_by_field_name("alternative").map(|n| n.id()) == Some(child.id())).then_some(1)
}

fn branch_step(parent: Node<'_>, child: Node<'_>) -> Option<(usize, usize)> {
    if parent.kind() == "if_expression" {
        return if_arm(parent, child).map(|index| (parent.start_byte(), index));
    }
    if parent.kind() != "match_arm" {
        return None;
    }
    let match_expr = parent
        .parent()
        .and_then(|block| block.parent())
        .filter(|expr| expr.kind() == "match_expression")?;
    Some((match_expr.start_byte(), parent.start_byte()))
}

pub(super) fn branch_path(node: Node<'_>) -> BranchPath {
    let mut path = Vec::new();
    let mut child = node;
    while let Some(parent) = child.parent() {
        if matches!(parent.kind(), "function_item" | "closure_expression") {
            break;
        }
        path.extend(branch_step(parent, child));
        child = parent;
    }
    path
}

fn mutually_exclusive(left: &BranchPath, right: &BranchPath) -> bool {
    left.iter().any(|(cond, left_arm)| {
        right
            .iter()
            .any(|(other, right_arm)| cond == other && left_arm != right_arm)
    })
}

fn conflicting_lines(entries: &[&BackendRoute]) -> Vec<usize> {
    let mut reported = BTreeSet::new();
    for (index, entry) in entries.iter().enumerate() {
        let conflicts = entries.iter().enumerate().any(|(other_index, other)| {
            other_index != index && !mutually_exclusive(&entry.branch_path, &other.branch_path)
        });
        if conflicts {
            reported.insert(entry.line);
        }
    }
    reported.into_iter().collect()
}

fn file_rust_duplicates(path: &str, routes: &[BackendRoute]) -> Vec<Finding> {
    let mut by_router: BTreeMap<(&str, &str, &str), Vec<&BackendRoute>> = BTreeMap::new();
    for route in routes {
        if let (Some(key), Some(method)) = (route.router_key.as_deref(), route.method.as_deref()) {
            by_router
                .entry((key, method, route.path.as_str()))
                .or_default()
                .push(route);
        }
    }
    by_router
        .into_iter()
        .filter(|(_, entries)| entries.len() > 1)
        .flat_map(|((_, method, route_path), entries)| {
            conflicting_lines(&entries).into_iter().map(move |line| {
                Finding::code(
                    path,
                    line,
                    CHECK_ID,
                    Severity::Error,
                    format!("duplicate Rust route '{method} {route_path}' on the same router"),
                )
            })
        })
        .collect()
}

pub(crate) fn rust_route_findings(facts: &RustFactsMap, checked: &Checked) -> Vec<Finding> {
    facts
        .iter()
        .filter(|(path, _)| checked.contains(*path))
        .flat_map(|(path, info)| file_rust_duplicates(path, &info.routes))
        .collect()
}
