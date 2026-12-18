use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::reports::findings::Finding;
use crate::syntax::parsing::compact_str;
use crate::syntax::{ParsedFile, line_of, named_children};

use super::{MAX_ELEMENTS, MAX_LENGTH, for_each_line, long_line_length, ordered_findings, record_element_count};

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
        .filter(|child| {
            !matches!(
                child.kind(),
                "attribute_item" | "comment" | "line_comment" | "block_comment"
            )
        })
        .count()
}

fn record_dense(
    node: Node<'_>,
    elements: usize,
    test_ranges: &[(usize, usize)],
    errors: &mut FxHashMap<usize, String>,
) {
    if elements > MAX_ELEMENTS && !overlaps(node.start_byte(), node.end_byte(), test_ranges) {
        record_element_count(errors, line_of(node), elements);
    }
}

fn dense_arrays(parsed: &ParsedFile, test_ranges: &[(usize, usize)], errors: &mut FxHashMap<usize, String>) {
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

fn dense_vec_macros(parsed: &ParsedFile, test_ranges: &[(usize, usize)], errors: &mut FxHashMap<usize, String>) {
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

fn record_long_lines(parsed: &ParsedFile, excluded: &[(usize, usize)], errors: &mut FxHashMap<usize, String>) {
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
    let mut errors = FxHashMap::default();
    if long_line {
        record_long_lines(parsed, &excluded_ranges(parsed, &test_ranges), &mut errors);
    }
    if dense {
        dense_arrays(parsed, &test_ranges, &mut errors);
        dense_vec_macros(parsed, &test_ranges, &mut errors);
    }
    ordered_findings(parsed, errors)
}
