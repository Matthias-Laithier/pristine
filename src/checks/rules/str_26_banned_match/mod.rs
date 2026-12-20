#[cfg(test)]
mod tests;

use tree_sitter::Node;

use crate::checks::core::readability_python::contract::finding;
use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile};

const MATCH_MESSAGE: &str =
    "Python match/case statements are banned; use if/elif/else instead (or a dict literal for 3+ constant values)";
const MATCH_KINDS: &[&str] = &["match_statement"];

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: "STR-26",
        anchor: FindingScope::Line,
        title: "Banned Python Match Statements",
        summary: "Python match/case statements. Use if/elif/else instead (or a dict literal for 3+ constant values).",
        languages: CheckLanguages::PythonOnly,
        run: check_banned_match,
    },
    visitor: NodeVisitor::Stateless {
        kinds: visitor_kinds,
        prefilter: visitor_prefilter,
        visit: visit_node,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = None;

fn visitor_kinds(language: Language) -> &'static [&'static str] {
    if language == Language::Python { MATCH_KINDS } else { &[] }
}

fn visitor_prefilter(parsed: &ParsedFile) -> bool {
    parsed.language == Language::Python && parsed.text.contains("match")
}

fn visit_node(parsed: &ParsedFile, node: Node<'_>, out: &mut Vec<Finding>) {
    out.push(finding(parsed, node, "STR-26", Severity::Error, MATCH_MESSAGE));
}

fn check_banned_match(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}
