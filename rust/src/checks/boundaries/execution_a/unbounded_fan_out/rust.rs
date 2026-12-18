use std::collections::BTreeMap;

use tree_sitter::Node;

use super::super::common;
use super::{CHECK_ID, RUST_BOUNDS, RUST_DYNAMIC_MARKERS, RUST_REQUIRED_TEXT, SCRIPT_FIX};
use crate::checks::boundaries::execution_b::rust_safety::is_in_rust_test_scope;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::python_scopes::ancestors;
use crate::syntax::{ParsedFile, line_of, named_children};

const JOIN_NAMES: &[&str] = &["join_all", "try_join_all"];
const RAYON_MARKERS: &[&str] = &["par_iter", "into_par_iter"];
const WRAPPERS: &[&str] = &["reference_expression", "parenthesized_expression", "await_expression"];

fn function_node<'a>(call: Node<'a>) -> Option<Node<'a>> {
    let mut function = call.child_by_field_name("function")?;
    while function.kind() == "generic_function" {
        function = function.child_by_field_name("function")?;
    }
    Some(function)
}

fn callee(parsed: &ParsedFile, call: Node<'_>) -> String {
    let function = common::compact(parsed, function_node(call));
    function.trim_start_matches("::").to_string()
}

fn is_join(callee: &str) -> bool {
    JOIN_NAMES.contains(&callee) || matches!(callee, "futures::future::join_all" | "futures::future::try_join_all")
}

fn scope<'a>(parsed: &'a ParsedFile, node: Node<'a>) -> Node<'a> {
    ancestors(node)
        .into_iter()
        .find(|ancestor| ancestor.kind() == "function_item")
        .unwrap_or_else(|| parsed.root())
}

fn is_spawn(parsed: &ParsedFile, call: Node<'_>, callee: &str) -> bool {
    if matches!(callee, "tokio::spawn" | "tokio::task::spawn") {
        return true;
    }
    if callee == "spawn" && parsed.text.contains("use tokio::spawn") {
        return true;
    }
    let Some(receiver) = callee.strip_suffix(".spawn") else {
        return false;
    };
    let scope = common::compact(parsed, Some(scope(parsed, call)));
    scope
        .split(';')
        .any(|statement| statement.contains("JoinSet::new") && statement.contains(&format!("letmut{receiver}")))
}

fn in_test_scope(parsed: &ParsedFile, node: Node<'_>) -> bool {
    is_in_rust_test_scope(parsed, node)
        || ancestors(node).into_iter().any(|ancestor| {
            ancestor.kind() == "mod_item" && parsed.text_of(ancestor.child_by_field_name("name")) == Some("tests")
        })
}

fn bounded(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let text = parsed.node_text(scope(parsed, node));
    RUST_BOUNDS.iter().any(|bound| text.contains(bound))
}

fn unwrap(node: Node<'_>) -> Node<'_> {
    if !WRAPPERS.contains(&node.kind()) {
        return node;
    }
    let inner = named_children(node).first().copied();
    inner.map_or(node, |node| unwrap(node))
}

fn integer(parsed: &ParsedFile, node: Node<'_>) -> Option<u64> {
    if node.kind() != "integer_literal" {
        return None;
    }
    parsed.node_text(node).replace('_', "").parse().ok()
}

fn small_range(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let text = common::compact(parsed, Some(node));
    let values = named_children(node);
    if text.ends_with("..") {
        return false;
    }
    let end = values.last().and_then(|value| integer(parsed, *value));
    let start = values.first().and_then(|value| integer(parsed, *value));
    match (start, end) {
        (Some(start), Some(end)) => end.saturating_sub(start) <= 4,
        (None, Some(end)) if text.starts_with("..") => end <= 4,
        _ => false,
    }
}

fn fixed_collection(parsed: &ParsedFile, node: Node<'_>) -> bool {
    match node.kind() {
        "tuple_expression" => true,
        "array_expression" => named_children(node).len() <= 4,
        "range_expression" => small_range(parsed, node),
        "macro_invocation" => {
            common::compact(parsed, node.child_by_field_name("macro")).ends_with("vec")
                && named_children(node)
                    .first()
                    .is_some_and(|tokens| named_children(*tokens).len() <= 4)
        }
        _ => false,
    }
}

fn dynamic_collection(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let node = unwrap(node);
    let text = common::compact(parsed, Some(node));
    if RAYON_MARKERS.iter().any(|marker| text.contains(marker)) || fixed_collection(parsed, node) {
        return false;
    }
    match node.kind() {
        "identifier" | "field_expression" | "array_expression" | "range_expression" => true,
        "call_expression" | "macro_invocation" | "binary_expression" | "let_condition" | "let_chain" => {
            RUST_DYNAMIC_MARKERS.iter().any(|marker| text.contains(marker))
        }
        _ => false,
    }
}

fn first_argument(call: Node<'_>) -> Option<Node<'_>> {
    call.child_by_field_name("arguments")
        .and_then(|arguments| named_children(arguments).first().copied())
}

fn spawned_loop(call: Node<'_>) -> Option<Node<'_>> {
    for ancestor in ancestors(call) {
        if matches!(ancestor.kind(), "function_item" | "closure_expression") {
            return None;
        }
        if matches!(ancestor.kind(), "for_expression" | "while_expression") {
            return Some(ancestor);
        }
    }
    None
}

fn loop_collection(loop_node: Node<'_>) -> Option<Node<'_>> {
    match loop_node.kind() {
        "for_expression" => loop_node.child_by_field_name("value"),
        "while_expression" => loop_node.child_by_field_name("condition"),
        _ => None,
    }
}

fn build_finding(parsed: &ParsedFile, call: Node<'_>, callee: &str, collection: Node<'_>) -> Option<Finding> {
    if in_test_scope(parsed, call) || bounded(parsed, call) || !dynamic_collection(parsed, collection) {
        return None;
    }
    let collection = common::compact(parsed, Some(collection));
    Some(common::check_finding!(
        parsed,
        line_of(call),
        Severity::Warning,
        format!("'{callee}' fans out over '{collection}' with no concurrency bound; {SCRIPT_FIX}"),
    ))
}

fn join_finding(parsed: &ParsedFile, call: Node<'_>, callee: &str) -> Option<Finding> {
    let collection = first_argument(call)?;
    build_finding(parsed, call, callee, collection)
}

fn spawn_finding(parsed: &ParsedFile, call: Node<'_>, callee: &str) -> Option<Finding> {
    if !is_spawn(parsed, call, callee) {
        return None;
    }
    let loop_node = spawned_loop(call)?;
    let collection = loop_collection(loop_node)?;
    build_finding(parsed, call, callee, collection)
}

fn rust_finding(parsed: &ParsedFile, call: Node<'_>) -> Option<Finding> {
    let callee = callee(parsed, call);
    if is_join(&callee) {
        return join_finding(parsed, call, &callee);
    }
    spawn_finding(parsed, call, &callee)
}

pub(super) fn rust_fan_out(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.is_test || !RUST_REQUIRED_TEXT.iter().any(|token| parsed.text.contains(token)) {
        return Vec::new();
    }
    let mut findings = BTreeMap::new();
    for call in parsed.nodes_of(&["call_expression"]) {
        if let Some(finding) = rust_finding(parsed, call) {
            findings.entry(finding.line).or_insert(finding);
        }
    }
    findings.into_values().collect()
}
