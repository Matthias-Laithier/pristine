use memchr::memchr_iter;
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Limit, Severity};
use crate::syntax::{FUNCTION_KINDS, ParsedFile, line_of};

pub const CHECK_ID: &str = "STR-2";
pub const FUNCTION_LINE_LIMIT: Limit = Limit::new(30, 50);
const MIN_FUNCTION_BYTES_PER_LINE: usize = 2;

fn non_blank_lines(parsed: &ParsedFile, start_row: usize, end_row: usize) -> usize {
    (start_row..=end_row)
        .filter(|&row| parsed.line_str(row + 1).is_some_and(|line| !line.trim().is_empty()))
        .count()
}

fn oversized_functions(parsed: &ParsedFile) -> Vec<(Node<'_>, usize, Severity)> {
    let target = FUNCTION_LINE_LIMIT.target;
    if memchr_iter(b'\n', parsed.bytes()).count() < target {
        return Vec::new();
    }
    let min_bytes = target * MIN_FUNCTION_BYTES_PER_LINE;
    let mut oversized = Vec::new();
    for node in parsed.nodes_of(FUNCTION_KINDS) {
        if node.end_byte() - node.start_byte() < min_bytes {
            continue;
        }
        let (start_row, end_row) = (node.start_position().row, node.end_position().row);
        if end_row - start_row < target {
            continue;
        }
        let count = non_blank_lines(parsed, start_row, end_row);
        if let Some(severity) = FUNCTION_LINE_LIMIT.severity_for(count) {
            oversized.push((node, count, severity));
        }
    }
    if oversized.len() > 1 {
        oversized.sort_by(|left, right| {
            left.0
                .start_byte()
                .cmp(&right.0.start_byte())
                .then_with(|| right.0.end_byte().cmp(&left.0.end_byte()))
        });
    }
    oversized
}

fn check_function_size(parsed: &ParsedFile) -> Vec<Finding> {
    let oversized = oversized_functions(parsed);
    if oversized.is_empty() {
        return Vec::new();
    }
    let limit = FUNCTION_LINE_LIMIT.describe();
    oversized
        .into_iter()
        .map(|(node, count, severity)| {
            let name = parsed.function_name(node);
            let message = format!(
                "function '{name}' has {count} non-blank lines ({limit}); extract cohesive named helpers — do NOT \
                 compress lines, chain statements with ';', or pass 6+ params to mechanical wrappers"
            );
            Finding::code(&parsed.path, line_of(node), CHECK_ID, severity, message)
        })
        .collect()
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Function Size",
    summary: "Function and method length, blank lines excluded (target 30, hard limit 50).",
    languages: CheckLanguages::All,
    run: check_function_size,
};
