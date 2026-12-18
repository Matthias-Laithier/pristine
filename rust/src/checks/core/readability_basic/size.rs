use memchr::memchr_iter;
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Limit, Severity};
use crate::syntax::{FUNCTION_KINDS, Language, ParsedFile, line_of};

pub const FILE_CHECK: FileCheck = FileCheck {
    check_id: "STR-1",
    title: "File Size",
    summary: "Code file length in lines, all lines counted (hard limit 200).",
    languages: CheckLanguages::All,
    run: check_file_size,
};

pub const FUNCTION_CHECK: FileCheck = FileCheck {
    check_id: "STR-2",
    title: "Function Size",
    summary: "Function and method length, blank lines excluded (target 30, hard limit 50).",
    languages: CheckLanguages::All,
    run: check_function_size,
};

const FILE_LINE_LIMIT: usize = 200;
const FUNCTION_LINE_LIMIT: Limit = Limit::new(30, 50);
const RUST_FUNCTION_KINDS: &[&str] = &["function_item"];
const MIN_FUNCTION_BYTES_PER_LINE: usize = 2;

fn check_file_size(parsed: &ParsedFile) -> Vec<Finding> {
    let line_count = parsed.line_count();
    if line_count <= FILE_LINE_LIMIT {
        return Vec::new();
    }
    let message = format!(
        "file has {line_count} lines (hard limit {FILE_LINE_LIMIT}); split along cohesive responsibilities with small \
         interfaces — do NOT compress formatting, strip blank lines, or slice into vague '_helpers'/'_part2' files"
    );
    vec![Finding::code(&parsed.path, 1, "STR-1", Severity::Error, message)]
}

fn non_blank_lines(parsed: &ParsedFile, start_row: usize, end_row: usize) -> usize {
    (start_row..=end_row)
        .filter(|&row| parsed.line_str(row + 1).is_some_and(|line| !line.trim().is_empty()))
        .count()
}

fn oversized<'a>(parsed: &ParsedFile, node: Node<'a>) -> Option<(Node<'a>, usize, Severity)> {
    let target = FUNCTION_LINE_LIMIT.target;
    let (start_row, end_row) = (node.start_position().row, node.end_position().row);
    if node.end_byte() - node.start_byte() < target * MIN_FUNCTION_BYTES_PER_LINE || end_row - start_row < target {
        return None;
    }
    let count = non_blank_lines(parsed, start_row, end_row);
    FUNCTION_LINE_LIMIT
        .severity_for(count)
        .map(|severity| (node, count, severity))
}

fn function_kinds(parsed: &ParsedFile) -> &[&str] {
    if parsed.language == Language::Rust {
        RUST_FUNCTION_KINDS
    } else {
        FUNCTION_KINDS
    }
}

fn oversized_functions(parsed: &ParsedFile) -> Vec<(Node<'_>, usize, Severity)> {
    if memchr_iter(b'\n', parsed.bytes()).count() < FUNCTION_LINE_LIMIT.target {
        return Vec::new();
    }
    let mut oversized: Vec<_> = parsed
        .nodes_of(function_kinds(parsed))
        .into_iter()
        .filter_map(|node| oversized(parsed, node))
        .collect();
    oversized.sort_by_key(|(node, _, _)| (node.start_byte(), std::cmp::Reverse(node.end_byte())));
    oversized
}

fn check_function_size(parsed: &ParsedFile) -> Vec<Finding> {
    let limit = FUNCTION_LINE_LIMIT.describe();
    oversized_functions(parsed)
        .into_iter()
        .map(|(node, count, severity)| {
            let name = parsed.function_name(node);
            let message = format!(
                "function '{name}' has {count} non-blank lines ({limit}); extract cohesive named helpers — do NOT \
                 compress lines, chain statements with ';', or pass 6+ params to mechanical wrappers"
            );
            Finding::code(&parsed.path, line_of(node), "STR-2", severity, message)
        })
        .collect()
}
