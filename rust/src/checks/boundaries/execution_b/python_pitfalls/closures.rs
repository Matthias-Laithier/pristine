use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::super::common::{callee_of, children, finding, tail};
use super::CHECK_ID;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::{line_of, owned_nodes, subtree_nodes};
use crate::syntax::python_scopes::{own_nodes, parameters};
use crate::syntax::{NESTED_SCOPE_KINDS, ParsedFile};

const CONTAINER_METHODS: &[&str] = &["append", "extend", "add", "setdefault", "insert"];
const COMPREHENSION_COLLECTION_KINDS: &[&str] =
    &["list_comprehension", "dictionary_comprehension", "set_comprehension"];
const CLOSURE_WRAPPERS: &[&str] = &["parenthesized_expression", "tuple", "list", "pair", "dictionary"];

fn target_names(parsed: &ParsedFile, node: Option<Node<'_>>, names: &mut FxHashSet<String>) {
    let Some(node) = node else {
        return;
    };
    if node.kind() == "identifier" {
        let name = parsed.node_text(node);
        if !name.is_empty() && name != "_" {
            names.insert(name.to_string());
        }
        return;
    }
    for child in children(node) {
        target_names(parsed, Some(child), names);
    }
}

fn is_non_reference_identifier(node: Node<'_>) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    if parent.kind() == "attribute" && parent.child_by_field_name("attribute") == Some(node) {
        return true;
    }
    parent.kind() == "keyword_argument" && parent.child_by_field_name("name") == Some(node)
}

fn free_references(parsed: &ParsedFile, body: Option<Node<'_>>, bound: &FxHashSet<String>) -> FxHashSet<String> {
    let Some(body) = body else {
        return FxHashSet::default();
    };
    subtree_nodes(body)
        .into_iter()
        .filter(|node| node.kind() == "identifier" && !is_non_reference_identifier(*node))
        .map(|node| parsed.node_text(node))
        .filter(|name| !name.is_empty() && !bound.contains(*name))
        .map(str::to_string)
        .collect()
}

fn lambda_param_name(parsed: &ParsedFile, child: Node<'_>) -> String {
    if child.kind() == "identifier" {
        return parsed.node_text(child).to_string();
    }
    if matches!(child.kind(), "default_parameter" | "typed_default_parameter") {
        return child
            .child_by_field_name("name")
            .map(|node| parsed.node_text(node))
            .unwrap_or("")
            .to_string();
    }
    if matches!(child.kind(), "list_splat_pattern" | "dictionary_splat_pattern") && child.named_child_count() > 0 {
        return child
            .named_child(0)
            .map(|node| parsed.node_text(node))
            .unwrap_or("")
            .to_string();
    }
    String::new()
}

fn lambda_param_names(parsed: &ParsedFile, node: Node<'_>) -> FxHashSet<String> {
    let Some(parameters) = node.child_by_field_name("parameters") else {
        return FxHashSet::default();
    };
    children(parameters)
        .into_iter()
        .map(|child| lambda_param_name(parsed, child))
        .filter(|name| !name.is_empty())
        .collect()
}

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
    if parent.kind() == "return_statement" {
        return true;
    }
    if parent.kind() == "assignment" {
        return parent
            .child_by_field_name("left")
            .is_some_and(|left| left.kind() == "subscript");
    }
    if parent.kind() == "argument_list"
        && let Some(call) = parent.parent()
        && call.kind() == "call"
    {
        return CONTAINER_METHODS.contains(&tail(callee_of(parsed, call).as_ref()));
    }
    false
}

fn name_escapes_in_block(parsed: &ParsedFile, block: Node<'_>, name: &str) -> bool {
    own_nodes(block, NESTED_SCOPE_KINDS, None).into_iter().any(|node| {
        node.kind() == "identifier" && parsed.node_text(node) == name && escapes_via_container_or_return(parsed, node)
    })
}

fn assigned_name(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    let parent = node.parent()?;
    if parent.kind() != "assignment" {
        return None;
    }
    let left = parent.child_by_field_name("left")?;
    (left.kind() == "identifier").then(|| parsed.node_text(left).to_string())
}

fn comprehension_lambdas(body: Node<'_>) -> Vec<Node<'_>> {
    if body.kind() == "lambda" {
        return vec![body];
    }
    owned_nodes(body, NESTED_SCOPE_KINDS)
        .into_iter()
        .filter(|node| {
            node.kind() == "lambda"
                && node
                    .parent()
                    .is_none_or(|parent| CLOSURE_WRAPPERS.contains(&parent.kind()))
        })
        .collect()
}

fn captured_names(
    parsed: &ParsedFile,
    function: Node<'_>,
    bound: &FxHashSet<String>,
    targets: &FxHashSet<String>,
) -> Vec<String> {
    let mut captured: Vec<_> = free_references(parsed, function.child_by_field_name("body"), bound)
        .into_iter()
        .filter(|name| targets.contains(name))
        .collect();
    captured.sort();
    captured
}

fn comprehension_closure_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = Vec::new();
    for comprehension in parsed.nodes_of(COMPREHENSION_COLLECTION_KINDS) {
        let mut targets = FxHashSet::default();
        for child in children(comprehension) {
            if child.kind() == "for_in_clause" {
                target_names(parsed, child.child_by_field_name("left"), &mut targets);
            }
        }
        let Some(body) = comprehension.child_by_field_name("body") else {
            continue;
        };
        if targets.is_empty() {
            continue;
        }
        for lambda in comprehension_lambdas(body) {
            let bound = lambda_param_names(parsed, lambda);
            let captured = captured_names(parsed, lambda, &bound, &targets);
            if let Some(name) = captured.first() {
                findings.push(finding(
                    parsed,
                    CHECK_ID,
                    line_of(lambda),
                    Severity::Warning,
                    format!("closure captures loop variable '{name}' by late binding; bind it via a default argument"),
                ));
            }
        }
    }
    findings
}

fn loop_node_finding(
    parsed: &ParsedFile,
    body: Node<'_>,
    node: Node<'_>,
    targets: &FxHashSet<String>,
) -> Option<Finding> {
    if node.kind() == "lambda" {
        let bound = lambda_param_names(parsed, node);
        let captured = captured_names(parsed, node, &bound, targets);
        let name = captured.first()?;
        let assigned = assigned_name(parsed, node);
        if !escapes_via_container_or_return(parsed, node)
            && !assigned
                .as_deref()
                .is_some_and(|assigned| name_escapes_in_block(parsed, body, assigned))
        {
            return None;
        }
        return Some(finding(
            parsed,
            CHECK_ID,
            line_of(node),
            Severity::Warning,
            format!("closure captures loop variable '{name}' by late binding; bind it via a default argument"),
        ));
    }
    if node.kind() != "function_definition" {
        return None;
    }
    let function_name = node
        .child_by_field_name("name")
        .map(|name| parsed.node_text(name))
        .unwrap_or("");
    let bound: FxHashSet<String> = parameters(&parsed.text, node).keys().cloned().collect();
    let captured = captured_names(parsed, node, &bound, targets);
    let captured_name = captured.first()?;
    if function_name.is_empty() || !name_escapes_in_block(parsed, body, function_name) {
        return None;
    }
    Some(finding(
        parsed,
        CHECK_ID,
        line_of(node),
        Severity::Warning,
        format!(
            "closure '{function_name}' captures loop variable '{captured_name}' by late binding; bind it via a default argument"
        ),
    ))
}

fn loop_closure_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = Vec::new();
    for loop_node in parsed.nodes_of(&["for_statement"]) {
        let mut targets = FxHashSet::default();
        target_names(parsed, loop_node.child_by_field_name("left"), &mut targets);
        let Some(body) = loop_node.child_by_field_name("body") else {
            continue;
        };
        if targets.is_empty() {
            continue;
        }
        for node in own_nodes(body, NESTED_SCOPE_KINDS, None) {
            if let Some(finding) = loop_node_finding(parsed, body, node, &targets) {
                findings.push(finding);
            }
        }
    }
    findings
}

pub(super) fn closure_trap_findings(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.is_test {
        return Vec::new();
    }
    let mut findings = comprehension_closure_findings(parsed);
    findings.extend(loop_closure_findings(parsed));
    findings
}
