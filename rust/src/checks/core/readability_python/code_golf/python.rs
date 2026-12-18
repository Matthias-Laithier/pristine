use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::reports::findings::{Finding, Severity};
use crate::syntax::{ParsedFile, line_of, named_children};

use super::super::contract::{children, finding, is_ellipsis, sole_statement};
use super::{
    MAX_ELEMENTS, MAX_LENGTH, SEMICOLON_MSG, for_each_line, line_finding, long_line_length, nested_ternaries,
    ordered_findings, record_element_count, same_line_lines,
};

const MAX_HELPER_PARAMS: usize = 10;

fn dense_lines(parsed: &ParsedFile) -> Vec<Finding> {
    let mut errors: FxHashMap<usize, String> = FxHashMap::default();
    let mut dense = false;
    for_each_line(&parsed.text, |line, _, text| {
        if let Some(length) = long_line_length(text) {
            errors.insert(
                line,
                format!("Python line has {length} characters (limit {MAX_LENGTH}); split it across lines"),
            );
        }
        dense |= text.as_bytes().iter().filter(|byte| **byte == b',').count() >= MAX_ELEMENTS;
    });
    if dense {
        collect_dense_literals(parsed, &mut errors);
    }
    ordered_findings(parsed, errors)
}

fn literal_line_counts(literal: Node<'_>) -> FxHashMap<usize, usize> {
    let mut counts = FxHashMap::default();
    for item in named_children(literal) {
        if item.kind() != "comment" {
            *counts.entry(line_of(item)).or_default() += 1;
        }
    }
    counts
}

fn collect_dense_literals(parsed: &ParsedFile, errors: &mut FxHashMap<usize, String>) {
    for literal in parsed.nodes_of(&["list", "tuple", "set", "dictionary"]) {
        if literal.named_child_count() <= MAX_ELEMENTS {
            continue;
        }
        for (line, count) in literal_line_counts(literal) {
            record_element_count(errors, line, count);
        }
    }
}

fn function_ellipsis<'a>(body: Node<'a>) -> Option<Node<'a>> {
    if body.parent()?.kind() != "function_definition" {
        return None;
    }
    let only = sole_statement(body)?;
    is_ellipsis(only).then_some(only)
}

fn body_error(block: Node<'_>, has_ellipsis: bool, stub_file: bool) -> Option<(usize, &'static str)> {
    if has_ellipsis && let Some(ellipsis) = function_ellipsis(block) {
        if stub_file {
            return None;
        }
        return Some((
            line_of(ellipsis),
            "use an indented 'pass' instead of '...' as the sole function body",
        ));
    }
    let colon = block.prev_sibling();
    let first = children(block).first().copied();
    if let (Some(colon), Some(first)) = (colon, first)
        && colon.kind() == ":"
        && line_of(colon) == line_of(first)
    {
        return Some((line_of(first), "start the body on a new line after ':'"));
    }
    None
}

fn has_inline_code(text: &str) -> bool {
    text.match_indices(':').any(|(index, _)| {
        text[index + 1..]
            .trim_start_matches([' ', '\t', '\x0b', '\x0c'])
            .chars()
            .next()
            .is_some_and(|character| !matches!(character, '\r' | '\n'))
    })
}

fn py_packed_statements(parsed: &ParsedFile) -> Vec<Finding> {
    let has_semicolon = parsed.text.contains(';');
    let has_ellipsis = parsed.text.contains("...");
    if !has_semicolon && !has_ellipsis && !has_inline_code(&parsed.text) {
        return Vec::new();
    }
    let stub_file = parsed.path.ends_with(".pyi");
    let mut reported = FxHashSet::default();
    let mut findings = Vec::new();
    for block in parsed.nodes_of(&["module", "block"]) {
        if let Some((line, message)) = body_error(block, has_ellipsis, stub_file) {
            reported.insert(line);
            findings.push(line_finding(parsed, line, Severity::Error, message));
        }
        if !has_semicolon {
            continue;
        }
        for line in same_line_lines(block, &["comment"], &mut reported) {
            findings.push(line_finding(parsed, line, Severity::Error, SEMICOLON_MSG));
        }
    }
    findings
}

fn py_nested_ternaries(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.text.contains("if") || !parsed.text.contains("else") {
        return Vec::new();
    }
    nested_ternaries(parsed, "conditional_expression", |parent, child| {
        (parent.named_child_count() >= 3).then(|| parent.named_child(2) != Some(child))
    })
}

fn py_param_count(parsed: &ParsedFile, function: Node<'_>) -> usize {
    let Some(parameters) = function.child_by_field_name("parameters") else {
        return 0;
    };
    let names: Vec<&str> = named_children(parameters)
        .into_iter()
        .filter(|parameter| {
            matches!(
                parameter.kind(),
                "identifier" | "typed_parameter" | "default_parameter" | "typed_default_parameter"
            )
        })
        .map(|parameter| {
            let name = named_children(parameter).first().copied().unwrap_or(parameter);
            parsed.node_text(name)
        })
        .collect();
    names.len() - usize::from(names.first().is_some_and(|name| matches!(*name, "self" | "cls")))
}

fn py_param_soup_helpers(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.text.contains("def") {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for function in parsed.nodes_of(&["function_definition"]) {
        let name = function
            .child_by_field_name("name")
            .map_or("", |node| parsed.node_text(node));
        if !name.starts_with('_') || name.starts_with("__") {
            continue;
        }
        let count = py_param_count(parsed, function);
        if count >= MAX_HELPER_PARAMS {
            let message = format!(
                "private helper '{name}' takes {count} parameters; group related inputs into a cohesive type instead of \
                 mechanically slicing a long function into a parameter-soup wrapper"
            );
            findings.push(finding(parsed, function, "STR-25", Severity::Warning, message));
        }
    }
    findings
}

pub(super) fn python_code_golf(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = dense_lines(parsed);
    findings.extend(py_packed_statements(parsed));
    findings.extend(py_nested_ternaries(parsed));
    findings.extend(py_param_soup_helpers(parsed));
    findings
}
