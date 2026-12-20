mod locks;
mod rules;

use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::files::is_non_production_rust_target;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile, is_in_rust_test_scope, line_of};

use rules::{ActiveMask, is_binary_path, message};

const VISITOR_KINDS: &[&str] = &[
    "unsafe_block",
    "function_modifiers",
    "impl_item",
    "trait_item",
    "attribute_item",
    "inner_attribute_item",
    "macro_invocation",
    "static_item",
    "let_declaration",
    "call_expression",
];

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: "SAFE-42",
        anchor: FindingScope::Line,
        title: "Rust Safety, Panic, and Footgun Hygiene",
        summary: rules::SUMMARY,
        languages: CheckLanguages::RustOnly,
        run: check_rust_safety,
    },
    visitor: NodeVisitor::Stateful {
        kinds: visitor_kinds,
        start: start_visitor,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/safety.rs",
    include_str!("tests/fixtures/unsafe_constructs.rs.txt"),
));

fn visitor_kinds(language: Language) -> &'static [&'static str] {
    if language == Language::Rust { VISITOR_KINDS } else { &[] }
}

struct RustSafetyVisitor {
    active: ActiveMask,
    is_binary: bool,
    findings: Vec<Finding>,
}

impl<'a> FileVisitor<'a> for RustSafetyVisitor {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        if !self.active.accepts(node.kind()) {
            return;
        }
        let Some(msg) = message(parsed, node, self.is_binary) else {
            return;
        };
        if is_in_rust_test_scope(parsed, node) {
            return;
        }
        self.findings.push(Finding::code(
            parsed.path.clone(),
            line_of(node),
            "SAFE-42",
            Severity::Error,
            msg,
        ));
    }

    fn finish(mut self: Box<Self>, _parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        if self.findings.len() > 1 {
            self.findings.sort_by(compare_findings);
        }
        out.extend(self.findings);
    }
}

fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    if !parsed.language.is_rust() || parsed.is_test || is_non_production_rust_target(parsed.pure_path()) {
        return None;
    }
    let active = ActiveMask::for_file(parsed);
    if active.is_empty() {
        return None;
    }
    Some(Box::new(RustSafetyVisitor {
        active,
        is_binary: is_binary_path(parsed),
        findings: Vec::new(),
    }))
}

pub fn check_rust_safety(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}

fn compare_findings(left: &Finding, right: &Finding) -> std::cmp::Ordering {
    left.line
        .cmp(&right.line)
        .then_with(|| left.message.cmp(&right.message))
}

#[cfg(test)]
mod tests;
