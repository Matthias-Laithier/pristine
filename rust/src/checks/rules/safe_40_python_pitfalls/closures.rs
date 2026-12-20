use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::common::warning;
use crate::reports::findings::Finding;
use crate::syntax::parsing::{line_of, owned_nodes, subtree_nodes};
use crate::syntax::{NESTED_SCOPE_KINDS, ParsedFile, named_children};

const CHECK_ID: &str = "SAFE-40";
const COMPREHENSIONS: &[&str] = &["list_comprehension", "dictionary_comprehension", "set_comprehension"];
pub(super) const CLOSURE_WRAPPERS: &[&str] = &["parenthesized_expression", "tuple", "list", "pair", "dictionary"];

pub(super) fn target_names(parsed: &ParsedFile, node: Option<Node<'_>>, names: &mut FxHashSet<String>) {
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
    for child in named_children(node) {
        target_names(parsed, Some(child), names);
    }
}

fn is_non_reference_identifier(node: Node<'_>) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    (parent.kind() == "attribute" && parent.child_by_field_name("attribute") == Some(node))
        || (parent.kind() == "keyword_argument" && parent.child_by_field_name("name") == Some(node))
}

pub(super) fn free_references(
    parsed: &ParsedFile,
    body: Option<Node<'_>>,
    bound: &FxHashSet<String>,
) -> FxHashSet<String> {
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
    let named = |node: Node<'_>| parsed.node_text(node).to_string();
    match child.kind() {
        "identifier" => named(child),
        "default_parameter" | "typed_default_parameter" => {
            child.child_by_field_name("name").map_or_else(String::new, named)
        }
        "list_splat_pattern" | "dictionary_splat_pattern" if child.named_child_count() > 0 => {
            child.named_child(0).map_or_else(String::new, named)
        }
        _ => String::new(),
    }
}

pub(super) fn lambda_param_names(parsed: &ParsedFile, node: Node<'_>) -> FxHashSet<String> {
    let Some(parameters) = node.child_by_field_name("parameters") else {
        return FxHashSet::default();
    };
    named_children(parameters)
        .into_iter()
        .map(|child| lambda_param_name(parsed, child))
        .filter(|name| !name.is_empty())
        .collect()
}

pub(super) fn captured_names(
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

fn lambda_finding(parsed: &ParsedFile, lambda: Node<'_>, targets: &FxHashSet<String>) -> Option<Finding> {
    let bound = lambda_param_names(parsed, lambda);
    let captured = captured_names(parsed, lambda, &bound, targets);
    let name = captured.first()?;
    let message = format!("closure captures loop variable '{name}' by late binding; bind it via a default argument");
    Some(warning(parsed, CHECK_ID, line_of(lambda), message))
}

fn comprehension_findings(parsed: &ParsedFile, comprehension: Node<'_>) -> Vec<Finding> {
    let mut targets = FxHashSet::default();
    for child in named_children(comprehension)
        .into_iter()
        .filter(|child| child.kind() == "for_in_clause")
    {
        target_names(parsed, child.child_by_field_name("left"), &mut targets);
    }
    let Some(body) = comprehension
        .child_by_field_name("body")
        .filter(|_| !targets.is_empty())
    else {
        return Vec::new();
    };
    comprehension_lambdas(body)
        .into_iter()
        .filter_map(|lambda| lambda_finding(parsed, lambda, &targets))
        .collect()
}

pub(super) fn closure_trap_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let has_lambda = parsed.text.contains("lambda");
    let has_for = parsed.text.contains("for");
    if parsed.is_test || !has_for || (!has_lambda && !parsed.text.contains("def")) {
        return Vec::new();
    }
    let mut findings = Vec::new();
    if has_lambda {
        findings.extend(
            parsed
                .nodes_of(COMPREHENSIONS)
                .into_iter()
                .flat_map(|comprehension| comprehension_findings(parsed, comprehension)),
        );
    }
    findings.extend(super::loop_closures::loop_closure_findings(parsed));
    findings
}
