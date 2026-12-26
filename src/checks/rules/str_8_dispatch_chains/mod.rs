use rustc_hash::FxHashMap;

use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{IF_KINDS, Language, ParsedFile, children_by_field, line_of, named_children};

mod subjects;
#[cfg(test)]
mod tests;

use subjects::{
    CASE_MINIMUM, CHAIN_FIX, CHECK_ID, RUST_CHAIN_FIX, SUBJECT_PREVIEW_LENGTH, SWITCH_FIX, is_constant_case, operands,
    subject_counts,
};

const RUST_DISPATCH_KINDS: &[&str] = &["if_expression"];
const PYTHON_DISPATCH_KINDS: &[&str] = &["if_statement"];
const SCRIPT_DISPATCH_KINDS: &[&str] = &["if_statement", "switch_statement"];

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: CHECK_ID,
        anchor: FindingScope::Line,
        title: "Value Dispatch",
        summary: "Dispatch on 3+ constants: if/else-if chain (error), JS/TS switch (warning). In Rust, use match for value dispatch.",
        languages: CheckLanguages::All,
        run: check_dispatch_chains,
    },
    visitor: NodeVisitor::Stateful {
        kinds: visitor_kinds,
        start: start_visitor,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/dispatch.rs",
    "fn label(code: u8) -> u8 {\n    if code == 1 { 10 } else if code == 2 { 20 } else if code == 3 { 30 } else { 0 }\n}\n",
));

fn switch_finding(parsed: &ParsedFile, switch: tree_sitter::Node<'_>) -> Option<Finding> {
    let body = switch.child_by_field_name("body")?;
    let count = named_children(body)
        .into_iter()
        .filter(|case| case.kind() == "switch_case" && is_constant_case(parsed, *case))
        .count();
    if count < CASE_MINIMUM {
        return None;
    }
    let message = format!("{} dispatches on {count} constant cases; {SWITCH_FIX}", switch.kind());
    Some(Finding::code(
        &parsed.path,
        line_of(switch),
        CHECK_ID,
        Severity::Warning,
        message,
    ))
}

fn chain_finding(
    parsed: &ParsedFile,
    head: tree_sitter::Node<'_>,
    branches: &[tree_sitter::Node<'_>],
) -> Option<Finding> {
    let (subject, maximum) = subject_counts(parsed, branches)
        .into_iter()
        .rev()
        .max_by_key(|(_, count)| *count)?;
    if maximum < CASE_MINIMUM {
        return None;
    }
    let preview: String = subject.chars().take(SUBJECT_PREVIEW_LENGTH).collect();
    let fix = if parsed.language == Language::Rust {
        RUST_CHAIN_FIX
    } else {
        CHAIN_FIX
    };
    let message = format!("if/else-if chain compares '{preview}' to {maximum} constants; {fix}");
    Some(Finding::code(
        &parsed.path,
        line_of(head),
        CHECK_ID,
        Severity::Error,
        message,
    ))
}

fn python_chain_findings(parsed: &ParsedFile, if_nodes: &[tree_sitter::Node<'_>]) -> Vec<Finding> {
    let mut findings = Vec::new();
    for &head in if_nodes {
        let mut branches: Vec<_> = children_by_field(head, "alternative")
            .into_iter()
            .filter(|child| child.kind() == "elif_clause")
            .collect();
        if branches.len() + 1 < CASE_MINIMUM {
            continue;
        }
        branches.insert(0, head);
        findings.extend(chain_finding(parsed, head, &branches));
    }
    findings
}

fn else_if_of(node: tree_sitter::Node<'_>) -> Option<tree_sitter::Node<'_>> {
    let alternative = node.child_by_field_name("alternative")?;
    if IF_KINDS.contains(&alternative.kind()) {
        return Some(alternative);
    }
    let inner = operands(alternative);
    (inner.len() == 1 && IF_KINDS.contains(&inner[0].kind())).then(|| inner[0])
}

fn general_chain_findings(parsed: &ParsedFile, if_nodes: &[tree_sitter::Node<'_>]) -> Vec<Finding> {
    let mut next_if: FxHashMap<usize, tree_sitter::Node<'_>> = FxHashMap::default();
    let mut else_ifs = Vec::new();
    for &node in if_nodes {
        if let Some(alternative) = else_if_of(node) {
            next_if.insert(node.start_byte(), alternative);
            else_ifs.push(alternative.start_byte());
        }
    }
    if next_if.is_empty() && !parsed.has_kind("elif_clause") {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for &head in if_nodes {
        if else_ifs.contains(&head.start_byte()) {
            continue;
        }
        let mut branches = Vec::new();
        let mut current = Some(head);
        while let Some(branch) = current {
            branches.push(branch);
            current = next_if.get(&branch.start_byte()).copied();
        }
        if branches.len() >= CASE_MINIMUM {
            findings.extend(chain_finding(parsed, head, &branches));
        }
    }
    findings
}

fn visitor_kinds(language: Language) -> &'static [&'static str] {
    match language {
        Language::Rust => RUST_DISPATCH_KINDS,
        Language::Python => PYTHON_DISPATCH_KINDS,
        Language::JavaScript | Language::TypeScript | Language::Tsx => SCRIPT_DISPATCH_KINDS,
    }
}

struct DispatchVisitor<'a> {
    check_ifs: bool,
    if_nodes: Vec<tree_sitter::Node<'a>>,
    switch_findings: Vec<Finding>,
}

impl<'a> FileVisitor<'a> for DispatchVisitor<'a> {
    fn visit(&mut self, parsed: &'a ParsedFile, node: tree_sitter::Node<'a>) {
        if node.kind() == "switch_statement" {
            if let Some(hit) = switch_finding(parsed, node) {
                self.switch_findings.push(hit);
            }
        } else if self.check_ifs {
            self.if_nodes.push(node);
        }
    }

    fn finish(self: Box<Self>, parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        if parsed.language == Language::Python && parsed.has_kind("elif_clause") {
            out.extend(python_chain_findings(parsed, &self.if_nodes));
        } else if parsed.language != Language::Python && self.if_nodes.len() >= CASE_MINIMUM {
            out.extend(general_chain_findings(parsed, &self.if_nodes));
        }
        out.extend(self.switch_findings);
    }
}

fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    let text = parsed.text.as_str();
    let check_ifs = match parsed.language {
        Language::Rust => text.contains("if"),
        Language::Python => text.contains("elif"),
        Language::JavaScript | Language::TypeScript | Language::Tsx => text.contains("else"),
    };
    let check_switches = parsed.language.is_script() && text.contains("switch");
    if !check_ifs && !check_switches {
        return None;
    }
    Some(Box::new(DispatchVisitor {
        check_ifs,
        if_nodes: Vec::new(),
        switch_findings: Vec::new(),
    }))
}

fn check_dispatch_chains(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}
