use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile, line_of};

use super::{children, finding, is_ellipsis, sole_statement};

const MAX_LENGTH: usize = 300;
const MAX_ELEMENTS: usize = 20;
const MAX_HELPER_PARAMS: usize = 10;
const MAX_TERNARY_CHAIN_DEPTH: usize = 4;
const MAX_NESTED_BRANCH_TERNARY_DEPTH: usize = 3;
const SEMICOLON_MSG: &str = concat!(
    "multiple statements packed onto one line with ';'; put each statement on its own line and refactor cleanly ",
    "instead of compressing code to stay under line limits"
);
const TERNARY_MSG: &str = concat!(
    "nested ternary expression; replace with an explicit if/elif/else or lookup table instead of flattening ",
    "control flow into code golf"
);
const PARAM_SOUP_MSG: &str = concat!(
    "private helper '{}' takes {} parameters; group related inputs into a cohesive type instead of mechanically ",
    "slicing a long function into a parameter-soup wrapper"
);
const IIFE_MSG: &str = concat!(
    "synchronous inline IIFE inside a function body; extract a named helper or use clear control flow instead of ",
    "wrapping blocks to flatten nesting"
);

fn line_finding(parsed: &ParsedFile, line: usize, severity: Severity, message: impl Into<String>) -> Finding {
    Finding::code(parsed.path.clone(), line, "STR-25", severity, message)
}

fn python_lines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut characters = text.char_indices();
    while let Some((index, character)) = characters.next() {
        let boundary = matches!(
            character,
            '\n' | '\r' | '\x0b' | '\x0c' | '\x1c' | '\x1d' | '\x1e' | '\u{85}' | '\u{2028}' | '\u{2029}'
        );
        if !boundary {
            continue;
        }
        lines.push(&text[start..index]);
        start = index + character.len_utf8();
        if character == '\r' && text[start..].starts_with('\n') {
            characters.next();
            start += 1;
        }
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

fn dense_lines(parsed: &ParsedFile) -> Vec<Finding> {
    let mut errors: FxHashMap<usize, String> = FxHashMap::default();
    for (index, text) in python_lines(&parsed.text).into_iter().enumerate() {
        let length = text.chars().count();
        if length > MAX_LENGTH {
            errors.insert(
                index + 1,
                format!("Python line has {length} characters (limit {MAX_LENGTH}); split it across lines"),
            );
        }
    }
    for literal in parsed.nodes_of(&["list", "tuple", "set", "dictionary"]) {
        if literal.named_child_count() <= MAX_ELEMENTS {
            continue;
        }
        let mut counts: FxHashMap<usize, usize> = FxHashMap::default();
        let mut order = Vec::new();
        for item in children(literal) {
            if item.kind() == "comment" {
                continue;
            }
            let line = line_of(item);
            if !counts.contains_key(&line) {
                order.push(line);
            }
            *counts.entry(line).or_default() += 1;
        }
        for line in order {
            let count = counts.get(&line).copied().unwrap_or(0);
            if count > MAX_ELEMENTS {
                errors.entry(line).or_insert_with(|| {
                    format!("{count} collection elements on one line (limit {MAX_ELEMENTS}); split the data")
                });
            }
        }
    }
    let mut errors: Vec<(usize, String)> = errors.into_iter().collect();
    errors.sort_by_key(|(line, _)| *line);
    errors
        .into_iter()
        .map(|(line, message)| line_finding(parsed, line, Severity::Error, message))
        .collect()
}

fn function_ellipsis<'a>(body: Node<'a>) -> Option<Node<'a>> {
    let parent = body.parent()?;
    if parent.kind() != "function_definition" {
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

fn same_line_lines(block: Node<'_>, skip_kinds: &[&str], reported: &mut FxHashSet<usize>) -> Vec<usize> {
    let mut previous = None;
    let mut lines = Vec::new();
    for child in children(block) {
        if skip_kinds.contains(&child.kind()) {
            continue;
        }
        let current = line_of(child);
        if previous == Some(current) && reported.insert(current) {
            lines.push(current);
        }
        previous = Some(current);
    }
    lines
}

fn py_packed_statements(parsed: &ParsedFile) -> Vec<Finding> {
    let has_semicolon = parsed.text.contains(';');
    let has_ellipsis = parsed.text.contains("...");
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

fn ternary_depth(node: Node<'_>, kind: &str) -> usize {
    let mut depth = 1;
    let mut current = node.parent();
    while let Some(parent) = current {
        if parent.kind() == kind {
            depth += 1;
        } else if parent.kind() != "parenthesized_expression" {
            break;
        }
        current = parent.parent();
    }
    depth
}

fn unwrap_parent<'a>(node: Node<'a>) -> (Node<'a>, Option<Node<'a>>) {
    let mut child = node;
    let mut parent = node.parent();
    while let Some(parent_node) = parent {
        if parent_node.kind() != "parenthesized_expression" {
            break;
        }
        child = parent_node;
        parent = child.parent();
    }
    (child, parent)
}

fn py_nested_ternaries(parsed: &ParsedFile) -> Vec<Finding> {
    let mut reported = FxHashSet::default();
    let mut findings = Vec::new();
    for node in parsed.nodes_of(&["conditional_expression"]) {
        let (child, parent) = unwrap_parent(node);
        let Some(parent) = parent else {
            continue;
        };
        if parent.kind() != "conditional_expression" || parent.named_child_count() < 3 {
            continue;
        }
        let in_non_else = parent.named_child(2) != Some(child);
        let depth = ternary_depth(node, "conditional_expression");
        let limit = if in_non_else {
            MAX_NESTED_BRANCH_TERNARY_DEPTH
        } else {
            MAX_TERNARY_CHAIN_DEPTH
        };
        let line = line_of(node);
        if depth >= limit && reported.insert(line) {
            findings.push(finding(parsed, node, "STR-25", Severity::Warning, TERNARY_MSG));
        }
    }
    findings
}

fn py_param_count(parsed: &ParsedFile, function: Node<'_>) -> usize {
    let Some(parameters) = function.child_by_field_name("parameters") else {
        return 0;
    };
    let names: Vec<&str> = children(parameters)
        .into_iter()
        .filter(|parameter| {
            matches!(
                parameter.kind(),
                "identifier" | "typed_parameter" | "default_parameter" | "typed_default_parameter"
            )
        })
        .map(|parameter| {
            let name = if parameter.named_child_count() > 0 {
                parameter.named_child(0).unwrap_or(parameter)
            } else {
                parameter
            };
            parsed.node_text(name)
        })
        .collect();
    names.len() - usize::from(names.first().is_some_and(|name| matches!(*name, "self" | "cls")))
}

fn py_param_soup_helpers(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = Vec::new();
    for function in parsed.nodes_of(&["function_definition"]) {
        let name = function
            .child_by_field_name("name")
            .map(|node| parsed.node_text(node))
            .unwrap_or("");
        if !name.starts_with('_') || name.starts_with("__") {
            continue;
        }
        let count = py_param_count(parsed, function);
        if count >= MAX_HELPER_PARAMS {
            findings.push(finding(
                parsed,
                function,
                "STR-25",
                Severity::Warning,
                PARAM_SOUP_MSG
                    .replacen("{}", name, 1)
                    .replacen("{}", &count.to_string(), 1),
            ));
        }
    }
    findings
}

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
    let mut reported = FxHashSet::default();
    let mut findings = Vec::new();
    for node in parsed.nodes_of(&["ternary_expression"]) {
        let (child, parent) = unwrap_parent(node);
        let Some(parent) = parent else {
            continue;
        };
        if parent.kind() != "ternary_expression" {
            continue;
        }
        let in_consequent = parent.child_by_field_name("consequence") == Some(child);
        let depth = ternary_depth(node, "ternary_expression");
        let limit = if in_consequent {
            MAX_NESTED_BRANCH_TERNARY_DEPTH
        } else {
            MAX_TERNARY_CHAIN_DEPTH
        };
        let line = line_of(node);
        if depth >= limit && reported.insert(line) {
            findings.push(finding(parsed, node, "STR-25", Severity::Warning, TERNARY_MSG));
        }
    }
    findings
}

fn is_inside_function(node: Node<'_>) -> bool {
    let mut current = node.parent();
    while let Some(parent) = current {
        if matches!(
            parent.kind(),
            "function_declaration" | "method_definition" | "arrow_function" | "function_expression"
        ) {
            return true;
        }
        current = parent.parent();
    }
    false
}

fn script_sync_iifes(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = Vec::new();
    for call in parsed.nodes_of(&["call_expression"]) {
        let Some(mut function) = call.child_by_field_name("function") else {
            continue;
        };
        while function.kind() == "parenthesized_expression" && function.named_child_count() == 1 {
            let Some(child) = function.named_child(0) else {
                break;
            };
            function = child;
        }
        if !matches!(function.kind(), "arrow_function" | "function_expression") {
            continue;
        }
        if parsed.node_text(function).trim_start().starts_with("async") || !is_inside_function(call) {
            continue;
        }
        if function
            .child_by_field_name("body")
            .is_some_and(|body| body.kind() == "statement_block")
        {
            findings.push(finding(parsed, call, "STR-25", Severity::Warning, IIFE_MSG));
        }
    }
    findings
}

fn check_code_golf(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language == Language::Python {
        let mut findings = dense_lines(parsed);
        findings.extend(py_packed_statements(parsed));
        findings.extend(py_nested_ternaries(parsed));
        findings.extend(py_param_soup_helpers(parsed));
        findings
    } else if parsed.language.is_script() {
        let mut findings = script_packed_statements(parsed);
        findings.extend(script_nested_ternaries(parsed));
        findings.extend(script_sync_iifes(parsed));
        findings
    } else {
        Vec::new()
    }
}

pub(crate) const CODE_GOLF: FileCheck = FileCheck {
    check_id: "STR-25",
    title: "Code Golf and Artificial Compression",
    summary: concat!(
        "Python lines over 300 characters or over 20 elements of one collection literal per line. ",
        "Multiple statements packed onto one line with ';', inline Python bodies, and sole ellipsis function bodies (allowed in .pyi), ",
        "deeply nested ternaries (depth >= 3 or nested in true/consequent branch), ",
        "Python private helpers taking 10+ parameters, and synchronous inline IIFEs inside JS/TS function bodies."
    ),
    languages: CheckLanguages::All,
    run: check_code_golf,
};
