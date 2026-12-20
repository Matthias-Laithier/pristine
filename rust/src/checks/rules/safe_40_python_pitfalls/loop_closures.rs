use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::closures::{CLOSURE_WRAPPERS, captured_names, lambda_param_names, target_names};
use super::common::{callee_of, tail, warning};
use crate::reports::findings::Finding;
use crate::syntax::parsing::line_of;
use crate::syntax::python_scopes::{own_nodes, parameters};
use crate::syntax::{NESTED_SCOPE_KINDS, ParsedFile};

const CHECK_ID: &str = "SAFE-40";
const CONTAINER_METHODS: &[&str] = &["append", "extend", "add", "setdefault", "insert"];

fn escapes_via_container_or_return(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let mut current = node;
    while current
        .parent()
        .is_some_and(|parent| CLOSURE_WRAPPERS.contains(&parent.kind()))
    {
        current = current.parent().unwrap_or(current);
    }
    let Some(parent) = current.parent() else {
        return false;
    };
    match parent.kind() {
        "return_statement" => true,
        "assignment" => parent
            .child_by_field_name("left")
            .is_some_and(|left| left.kind() == "subscript"),
        "argument_list" => parent.parent().is_some_and(|call| {
            call.kind() == "call" && CONTAINER_METHODS.contains(&tail(callee_of(parsed, call).as_ref()))
        }),
        _ => false,
    }
}

fn name_escapes_in_block(parsed: &ParsedFile, block: Node<'_>, name: &str) -> bool {
    own_nodes(block, NESTED_SCOPE_KINDS, None).into_iter().any(|node| {
        node.kind() == "identifier" && parsed.node_text(node) == name && escapes_via_container_or_return(parsed, node)
    })
}

fn assigned_name_escapes(parsed: &ParsedFile, lambda: Node<'_>, body: Node<'_>) -> bool {
    let left = lambda
        .parent()
        .filter(|parent| parent.kind() == "assignment")
        .and_then(|parent| parent.child_by_field_name("left"))
        .filter(|left| left.kind() == "identifier");
    left.is_some_and(|left| name_escapes_in_block(parsed, body, parsed.node_text(left)))
}

fn lambda_closure_finding(
    parsed: &ParsedFile,
    body: Node<'_>,
    lambda: Node<'_>,
    targets: &FxHashSet<String>,
) -> Option<Finding> {
    let captured = captured_names(parsed, lambda, &lambda_param_names(parsed, lambda), targets);
    let name = captured.first()?;
    let assigned_escapes = assigned_name_escapes(parsed, lambda, body);
    if !escapes_via_container_or_return(parsed, lambda) && !assigned_escapes {
        return None;
    }
    let message = format!("closure captures loop variable '{name}' by late binding; bind it via a default argument");
    Some(warning(parsed, CHECK_ID, line_of(lambda), message))
}

fn function_closure_finding(
    parsed: &ParsedFile,
    body: Node<'_>,
    function: Node<'_>,
    targets: &FxHashSet<String>,
) -> Option<Finding> {
    let function_name = function
        .child_by_field_name("name")
        .map(|name| parsed.node_text(name))
        .unwrap_or("");
    let bound: FxHashSet<String> = parameters(&parsed.text, function).keys().cloned().collect();
    let captured = captured_names(parsed, function, &bound, targets);
    let captured_name = captured.first()?;
    if function_name.is_empty() || !name_escapes_in_block(parsed, body, function_name) {
        return None;
    }
    let message = format!(
        "closure '{function_name}' captures loop variable '{captured_name}' by late binding; bind it via a default argument"
    );
    Some(warning(parsed, CHECK_ID, line_of(function), message))
}

fn loop_body_findings(parsed: &ParsedFile, body: Node<'_>, targets: &FxHashSet<String>) -> Vec<Finding> {
    own_nodes(body, NESTED_SCOPE_KINDS, None)
        .into_iter()
        .filter_map(|node| match node.kind() {
            "lambda" => lambda_closure_finding(parsed, body, node, targets),
            "function_definition" => function_closure_finding(parsed, body, node, targets),
            _ => None,
        })
        .collect()
}

fn loop_findings(parsed: &ParsedFile, loop_node: Node<'_>) -> Vec<Finding> {
    let Some(body) = loop_node.child_by_field_name("body") else {
        return Vec::new();
    };
    let body_text = parsed.node_text(body);
    if !body_text.contains("lambda") && !body_text.contains("def") {
        return Vec::new();
    }
    let mut targets = FxHashSet::default();
    target_names(parsed, loop_node.child_by_field_name("left"), &mut targets);
    if targets.is_empty() {
        return Vec::new();
    }
    loop_body_findings(parsed, body, &targets)
}

pub(super) fn loop_closure_findings(parsed: &ParsedFile) -> Vec<Finding> {
    parsed
        .nodes_of(&["for_statement"])
        .into_iter()
        .flat_map(|loop_node| loop_findings(parsed, loop_node))
        .collect()
}
