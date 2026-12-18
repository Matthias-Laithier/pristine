mod python;
mod rust;
mod script;

use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile, line_of};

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

const MAX_LENGTH: usize = 300;
const MAX_ELEMENTS: usize = 20;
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

fn check_code_golf(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language == Language::Python {
        python::python_code_golf(parsed)
    } else if parsed.language.is_script() {
        script::script_code_golf(parsed)
    } else if parsed.language.is_rust() {
        rust::rust_code_golf(parsed)
    } else {
        Vec::new()
    }
}

fn line_finding(parsed: &ParsedFile, line: usize, severity: Severity, message: impl Into<String>) -> Finding {
    Finding::code(parsed.path.clone(), line, "STR-25", severity, message)
}

fn for_each_line(text: &str, mut visit: impl FnMut(usize, usize, &str)) {
    let mut start = 0;
    let mut line = 1;
    let mut characters = text.char_indices();
    while let Some((index, character)) = characters.next() {
        if !is_line_boundary(character) {
            continue;
        }
        visit(line, start, &text[start..index]);
        line += 1;
        start = index + character.len_utf8();
        if character == '\r' && text[start..].starts_with('\n') {
            characters.next();
            start += 1;
        }
    }
    if start < text.len() {
        visit(line, start, &text[start..]);
    }
}

fn is_line_boundary(character: char) -> bool {
    matches!(
        character,
        '\n' | '\r' | '\x0b' | '\x0c' | '\x1c' | '\x1d' | '\x1e' | '\u{85}' | '\u{2028}' | '\u{2029}'
    )
}

fn long_line_length(text: &str) -> Option<usize> {
    let length = text.chars().count();
    (text.len() > MAX_LENGTH && length > MAX_LENGTH).then_some(length)
}

fn record_element_count(errors: &mut FxHashMap<usize, String>, line: usize, count: usize) {
    if count > MAX_ELEMENTS {
        errors.entry(line).or_insert_with(|| {
            format!("{count} collection elements on one line (limit {MAX_ELEMENTS}); split the data")
        });
    }
}

fn ordered_findings(parsed: &ParsedFile, errors: FxHashMap<usize, String>) -> Vec<Finding> {
    let mut errors: Vec<(usize, String)> = errors.into_iter().collect();
    errors.sort_by_key(|(line, _)| *line);
    errors
        .into_iter()
        .map(|(line, message)| line_finding(parsed, line, Severity::Error, message))
        .collect()
}

fn same_line_lines(block: Node<'_>, skip_kinds: &[&str], reported: &mut rustc_hash::FxHashSet<usize>) -> Vec<usize> {
    let mut previous = None;
    let mut lines = Vec::new();
    for child in crate::syntax::named_children(block) {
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

fn nested_ternaries(
    parsed: &ParsedFile,
    kind: &str,
    in_branch: impl Fn(Node<'_>, Node<'_>) -> Option<bool>,
) -> Vec<Finding> {
    let mut reported = rustc_hash::FxHashSet::default();
    let mut findings = Vec::new();
    for node in parsed.nodes_of(&[kind]) {
        let (child, Some(parent)) = unwrap_parent(node) else {
            continue;
        };
        if parent.kind() != kind {
            continue;
        }
        let Some(in_branch) = in_branch(parent, child) else {
            continue;
        };
        let limit = if in_branch {
            MAX_NESTED_BRANCH_TERNARY_DEPTH
        } else {
            MAX_TERNARY_CHAIN_DEPTH
        };
        let line = line_of(node);
        if ternary_depth(node, kind) >= limit && reported.insert(line) {
            findings.push(line_finding(parsed, line, Severity::Warning, TERNARY_MSG));
        }
    }
    findings
}
