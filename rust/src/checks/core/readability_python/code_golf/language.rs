use super::super::contract::{SCRIPT_FUNCTION_KINDS, finding};
use super::{
    Errors, MAX_ELEMENTS, MAX_LENGTH, SEMICOLON_MSG, for_each_line, line_finding, long_line_length, nested_ternaries,
    ordered_findings, record_element_count, same_line_lines,
};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::compact_str;
use crate::syntax::{COMMENT_KINDS, ParsedFile, line_of, named_children};
use rustc_hash::FxHashSet;
use tree_sitter::Node;
const IIFE_MSG: &str = "synchronous inline IIFE inside a function body; extract a named helper or use clear control flow instead of wrapping blocks to flatten nesting";
fn is_cfg_test_attribute(text: &str) -> bool {
    let compact = compact_str(text);
    matches!(
        compact.as_ref(),
        "#[cfg(test)]" | "#![cfg(test)]" | "#[cfg(all(test))]" | "#![cfg(all(test))]"
    ) || compact.starts_with("#[cfg(all(test,")
        || compact.starts_with("#![cfg(all(test,")
}
fn attribute_target(attribute: Node<'_>) -> Option<Node<'_>> {
    if attribute.kind() == "inner_attribute_item" {
        return attribute.parent();
    }
    std::iter::successors(attribute.next_sibling(), |next| next.next_sibling())
        .find(|next| !matches!(next.kind(), "attribute_item" | "line_comment" | "block_comment"))
}
fn rust_test_ranges(parsed: &ParsedFile) -> Vec<(usize, usize)> {
    if !parsed.text.contains("cfg") {
        return Vec::new();
    }
    parsed
        .nodes_of(&["attribute_item", "inner_attribute_item"])
        .into_iter()
        .filter(|attribute| is_cfg_test_attribute(parsed.node_text(*attribute)))
        .filter_map(attribute_target)
        .map(|target| (target.start_byte(), target.end_byte()))
        .collect()
}
fn overlaps(start: usize, end: usize, ranges: &[(usize, usize)]) -> bool {
    ranges
        .iter()
        .any(|(range_start, range_end)| start < *range_end && *range_start < end)
}
fn array_elements(literal: Node<'_>) -> usize {
    named_children(literal)
        .into_iter()
        .filter(|child| child.kind() != "attribute_item" && !COMMENT_KINDS.contains(&child.kind()))
        .count()
}
fn record_dense(node: Node<'_>, elements: usize, test_ranges: &[(usize, usize)], errors: &mut Errors) {
    if elements > MAX_ELEMENTS && !overlaps(node.start_byte(), node.end_byte(), test_ranges) {
        record_element_count(errors, line_of(node), elements);
    }
}
fn dense_arrays(parsed: &ParsedFile, test_ranges: &[(usize, usize)], errors: &mut Errors) {
    for literal in parsed.nodes_of(&["array_expression"]) {
        if literal.start_position().row == literal.end_position().row {
            record_dense(literal, array_elements(literal), test_ranges, errors);
        }
    }
}
fn vec_macro<'a>(parsed: &'a ParsedFile, call: Node<'_>) -> Option<&'a str> {
    let name = parsed.text_of(call.child_by_field_name("macro"))?;
    (name == "vec" || name.ends_with("::vec")).then_some(name)
}
fn vec_elements(tree: Node<'_>) -> usize {
    let mut commas = 0usize;
    let mut trailing = false;
    let mut cursor = tree.walk();
    let count = usize::try_from(tree.child_count().saturating_sub(1)).unwrap_or(0);
    for child in tree.children(&mut cursor).take(count) {
        trailing = child.kind() == ",";
        commas += usize::from(trailing);
    }
    commas + usize::from(!trailing)
}
fn dense_vec_macros(parsed: &ParsedFile, test_ranges: &[(usize, usize)], errors: &mut Errors) {
    for call in parsed.nodes_of(&["macro_invocation"]) {
        if vec_macro(parsed, call).is_none() || call.start_position().row != call.end_position().row {
            continue;
        }
        let Some(tree) = named_children(call)
            .into_iter()
            .find(|child| child.kind() == "token_tree")
        else {
            continue;
        };
        record_dense(call, vec_elements(tree), test_ranges, errors);
    }
}
fn line_flags(text: &str) -> (bool, bool) {
    let mut long_line = false;
    let mut dense = false;
    for_each_line(text, |_, _, text| {
        long_line |= text.len() > MAX_LENGTH;
        dense |= text.as_bytes().iter().filter(|byte| **byte == b',').count() >= MAX_ELEMENTS;
    });
    (long_line, dense)
}
fn excluded_ranges(parsed: &ParsedFile, test_ranges: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let mut excluded = test_ranges.to_vec();
    if !parsed.text.contains('"') {
        return excluded;
    }
    for literal in parsed.nodes_of(&["string_literal", "raw_string_literal"]) {
        if literal.kind() == "raw_string_literal" || literal.start_position().row != literal.end_position().row {
            excluded.push((literal.start_byte(), literal.end_byte()));
        }
    }
    excluded
}
fn record_long_lines(parsed: &ParsedFile, excluded: &[(usize, usize)], errors: &mut Errors) {
    for_each_line(&parsed.text, |line, start, text| {
        if overlaps(start, start + text.len(), excluded) {
            return;
        }
        if let Some(length) = long_line_length(text) {
            errors.insert(
                line,
                format!("Rust line has {length} characters (limit {MAX_LENGTH}); split it across lines"),
            );
        }
    });
}
pub(super) fn rust_code_golf(parsed: &ParsedFile) -> Vec<Finding> {
    let (long_line, dense) = line_flags(&parsed.text);
    if !long_line && !dense {
        return Vec::new();
    }
    let test_ranges = rust_test_ranges(parsed);
    let mut errors = Errors::default();
    if long_line {
        record_long_lines(parsed, &excluded_ranges(parsed, &test_ranges), &mut errors);
    }
    if dense {
        dense_arrays(parsed, &test_ranges, &mut errors);
        dense_vec_macros(parsed, &test_ranges, &mut errors);
    }
    ordered_findings(parsed, errors)
}
fn packed(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.text.contains(';') {
        return Vec::new();
    }
    let mut reported = FxHashSet::default();
    parsed
        .nodes_of(&["statement_block", "program"])
        .into_iter()
        .filter(|block| block.kind() != "statement_block" || block.start_position().row != block.end_position().row)
        .flat_map(|block| same_line_lines(block, &["comment", "empty_statement"], &mut reported))
        .map(|line| line_finding(parsed, line, Severity::Error, SEMICOLON_MSG))
        .collect()
}
fn nested(parsed: &ParsedFile) -> Vec<Finding> {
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
fn iife(parsed: &ParsedFile, call: Node<'_>) -> Option<Finding> {
    let function = iife_function(call)?;
    if !matches!(function.kind(), "arrow_function" | "function_expression") {
        return None;
    }
    if parsed.node_text(function).trim_start().starts_with("async") {
        return None;
    }
    let inside_function = std::iter::successors(call.parent(), |parent| parent.parent())
        .any(|parent| SCRIPT_FUNCTION_KINDS.contains(&parent.kind()));
    let block_body = function
        .child_by_field_name("body")
        .is_some_and(|body| body.kind() == "statement_block");
    (inside_function && block_body).then(|| finding(parsed, call, "STR-25", Severity::Warning, IIFE_MSG))
}
fn iifes(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.text.contains("=>") && !parsed.text.contains("function") {
        return Vec::new();
    }
    parsed
        .nodes_of(&["call_expression"])
        .into_iter()
        .filter_map(|call| iife(parsed, call))
        .collect()
}
pub(super) fn script_code_golf(parsed: &ParsedFile) -> Vec<Finding> {
    [packed(parsed), nested(parsed), iifes(parsed)].concat()
}
