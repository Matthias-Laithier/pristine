use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::reports::findings::{Finding, Severity};
use crate::syntax::ParsedFile;

use super::super::contract::finding;
use super::{SEMICOLON_MSG, line_finding, nested_ternaries, same_line_lines};

const IIFE_MSG: &str = concat!(
    "synchronous inline IIFE inside a function body; extract a named helper or use clear control flow instead of ",
    "wrapping blocks to flatten nesting"
);
const FUNCTION_KINDS: &[&str] = &[
    "function_declaration",
    "method_definition",
    "arrow_function",
    "function_expression",
];

fn script_packed_statements(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.text.contains(';') {
        return Vec::new();
    }
    let mut reported = FxHashSet::default();
    let mut findings = Vec::new();
    for block in parsed.nodes_of(&["statement_block", "program"]) {
        if block.kind() == "statement_block" && block.start_position().row == block.end_position().row {
            continue;
        }
        for line in same_line_lines(block, &["comment", "empty_statement"], &mut reported) {
            findings.push(line_finding(parsed, line, Severity::Error, SEMICOLON_MSG));
        }
    }
    findings
}

fn script_nested_ternaries(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.text.contains('?') {
        return Vec::new();
    }
    nested_ternaries(parsed, "ternary_expression", |parent, child| {
        Some(parent.child_by_field_name("consequence") == Some(child))
    })
}

fn iife_function<'a>(call: Node<'a>) -> Option<Node<'a>> {
    let mut function = call.child_by_field_name("function")?;
    while function.kind() == "parenthesized_expression" && function.named_child_count() == 1 {
        function = function.named_child(0)?;
    }
    Some(function)
}

fn iife_finding(parsed: &ParsedFile, call: Node<'_>) -> Option<Finding> {
    let function = iife_function(call)?;
    if !matches!(function.kind(), "arrow_function" | "function_expression") {
        return None;
    }
    if parsed.node_text(function).trim_start().starts_with("async") {
        return None;
    }
    let inside_function = std::iter::successors(call.parent(), |parent| parent.parent())
        .any(|parent| FUNCTION_KINDS.contains(&parent.kind()));
    let block_body = function
        .child_by_field_name("body")
        .is_some_and(|body| body.kind() == "statement_block");
    (inside_function && block_body).then(|| finding(parsed, call, "STR-25", Severity::Warning, IIFE_MSG))
}

fn script_sync_iifes(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.text.contains("=>") && !parsed.text.contains("function") {
        return Vec::new();
    }
    parsed
        .nodes_of(&["call_expression"])
        .into_iter()
        .filter_map(|call| iife_finding(parsed, call))
        .collect()
}

pub(super) fn script_code_golf(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = script_packed_statements(parsed);
    findings.extend(script_nested_ternaries(parsed));
    findings.extend(script_sync_iifes(parsed));
    findings
}
