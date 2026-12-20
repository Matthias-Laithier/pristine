#[cfg(test)]
mod tests;

use memchr::memchr_iter;
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Limit, Severity};
use crate::syntax::{FUNCTION_KINDS, Language, ParsedFile, line_of};

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: "STR-2",
        anchor: FindingScope::Function,
        title: "Function Size",
        summary: "Function and method length, blank lines excluded (target 30, hard limit 50).",
        languages: CheckLanguages::All,
        run: check_function_size,
    },
    visitor: NodeVisitor::Stateful {
        kinds: visitor_kinds,
        start: start_visitor,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::generated("src/long_fn.rs", oversized_function));

const FUNCTION_LINE_LIMIT: Limit = Limit::new(30, 50);
const RUST_FUNCTION_KINDS: &[&str] = &["function_item"];
const MIN_FUNCTION_BYTES_PER_LINE: usize = 2;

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

fn visitor_kinds(language: Language) -> &'static [&'static str] {
    if language == Language::Rust {
        RUST_FUNCTION_KINDS
    } else {
        FUNCTION_KINDS
    }
}

struct FunctionSizeVisitor<'a> {
    oversized: Vec<(Node<'a>, usize, Severity)>,
}

impl<'a> FileVisitor<'a> for FunctionSizeVisitor<'a> {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        if let Some(hit) = oversized(parsed, node) {
            self.oversized.push(hit);
        }
    }

    fn finish(mut self: Box<Self>, parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        if self.oversized.is_empty() {
            return;
        }
        self.oversized
            .sort_by_key(|(node, _, _)| (node.start_byte(), std::cmp::Reverse(node.end_byte())));
        let limit = FUNCTION_LINE_LIMIT.describe();
        out.extend(self.oversized.into_iter().map(|(node, count, severity)| {
            let name = parsed.function_name(node);
            let message = format!(
                "function '{name}' has {count} non-blank lines ({limit}); extract cohesive named helpers — do NOT \
                 compress lines, chain statements with ';', or pass 6+ params to mechanical wrappers"
            );
            Finding::code(&parsed.path, line_of(node), "STR-2", severity, message)
        }));
    }
}

fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    if memchr_iter(b'\n', parsed.bytes()).count() < FUNCTION_LINE_LIMIT.target {
        return None;
    }
    Some(Box::new(FunctionSizeVisitor { oversized: Vec::new() }))
}

fn check_function_size(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}

#[cfg(test)]
fn oversized_function() -> String {
    let body: String = (0..55).map(|index| format!("    let v{index} = {index};\n")).collect();
    format!("fn long_work() {{\n{body}}}\n")
}
