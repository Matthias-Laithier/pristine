use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::checks::core::readability_python::contract::{finding, is_ellipsis, sole_statement};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{ParsedFile, line_of};

use super::{SEMICOLON_MSG, line_finding};

const MAX_HELPER_PARAMS: usize = 10;

pub(super) fn literal_line_counts(literal: Node<'_>) -> FxHashMap<usize, usize> {
    let mut counts = FxHashMap::default();
    let mut cursor = literal.walk();
    for item in literal.named_children(&mut cursor) {
        if item.kind() != "comment" {
            *counts.entry(line_of(item)).or_default() += 1;
        }
    }
    counts
}

fn first_non_comment_child(block: Node<'_>) -> Option<Node<'_>> {
    let mut cursor = block.walk();
    block
        .named_children(&mut cursor)
        .find(|child| child.kind() != "comment")
}

fn has_inline_prefix(bytes: &[u8], start_byte: usize) -> bool {
    let prefix = &bytes[..start_byte.min(bytes.len())];
    let line_start = memchr::memrchr(b'\n', prefix).map_or(0, |pos| pos + 1);
    prefix[line_start..].iter().any(|byte| !matches!(*byte, b' ' | b'\t'))
}

pub(super) fn body_error(
    parsed: &ParsedFile,
    block: Node<'_>,
    has_ellipsis: bool,
    stub_file: bool,
) -> Option<(usize, &'static str)> {
    if block.kind() != "block" {
        return None;
    }
    if has_ellipsis
        && let Some(only) = sole_statement(block)
        && is_ellipsis(only)
        && block
            .parent()
            .is_some_and(|parent| parent.kind() == "function_definition")
    {
        return (!stub_file).then_some((
            line_of(only),
            "use an indented 'pass' instead of '...' as the sole function body",
        ));
    }
    let first = first_non_comment_child(block)?;
    if !has_inline_prefix(parsed.bytes(), first.start_byte()) {
        return None;
    }
    let colon = block.prev_sibling()?;
    (colon.kind() == ":" && line_of(colon) == line_of(first))
        .then_some((line_of(first), "start the body on a new line after ':'"))
}

pub(super) fn collect_same_line(
    parsed: &ParsedFile,
    block: Node<'_>,
    reported: &mut FxHashSet<usize>,
    findings: &mut Vec<Finding>,
) {
    let mut previous = None;
    let mut cursor = block.walk();
    for child in block.named_children(&mut cursor) {
        if child.kind() == "comment" {
            continue;
        }
        let current = line_of(child);
        if previous == Some(current) && reported.insert(current) {
            findings.push(line_finding(parsed, current, Severity::Error, SEMICOLON_MSG));
        }
        previous = Some(current);
    }
}

pub(super) fn has_inline_code(bytes: &[u8]) -> bool {
    memchr::memchr_iter(b':', bytes).any(|index| {
        bytes[index + 1..]
            .iter()
            .find(|byte| !matches!(**byte, b' ' | b'\t' | b'\x0b' | b'\x0c'))
            .is_some_and(|byte| !matches!(*byte, b'\r' | b'\n'))
    })
}

fn py_param_count(parsed: &ParsedFile, function: Node<'_>) -> usize {
    let Some(parameters) = function.child_by_field_name("parameters") else {
        return 0;
    };
    let mut count = 0usize;
    let mut first_is_receiver = false;
    let mut cursor = parameters.walk();
    for parameter in parameters.named_children(&mut cursor) {
        if !matches!(
            parameter.kind(),
            "identifier" | "typed_parameter" | "default_parameter" | "typed_default_parameter"
        ) {
            continue;
        }
        if count == 0 {
            let name = parameter.named_child(0).unwrap_or(parameter);
            first_is_receiver = matches!(parsed.node_text(name), "self" | "cls");
        }
        count += 1;
    }
    count - usize::from(first_is_receiver)
}

pub(super) fn check_helper_params(parsed: &ParsedFile, function: Node<'_>) -> Option<Finding> {
    let name = function
        .child_by_field_name("name")
        .map_or("", |node| parsed.node_text(node));
    if !name.starts_with('_') || name.starts_with("__") {
        return None;
    }
    let count = py_param_count(parsed, function);
    if count < MAX_HELPER_PARAMS {
        return None;
    }
    let message = format!(
        "private helper '{name}' takes {count} parameters; group related inputs into a cohesive type instead of \
         mechanically slicing a long function into a parameter-soup wrapper"
    );
    Some(finding(parsed, function, "STR-25", Severity::Warning, message))
}
