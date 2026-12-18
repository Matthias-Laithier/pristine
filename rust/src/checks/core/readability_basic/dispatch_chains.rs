use rustc_hash::FxHashMap;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{IF_KINDS, Language, ParsedFile, children_by_field, line_of, named_children};

use super::dispatch_subjects::{
    CHAIN_FIX, CHECK_ID, DISPATCH_CASE_MINIMUM, RUST_CHAIN_FIX, SUBJECT_PREVIEW_LENGTH, SWITCH_FIX, branch_subject,
    is_constant, operands,
};

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Value Dispatch",
    summary: "Dispatch on 3+ constants: if/else-if chain (error), JS/TS switch (warning).",
    languages: CheckLanguages::All,
    run: check_dispatch_chains,
};

fn is_constant_case(parsed: &ParsedFile, case: tree_sitter::Node<'_>) -> bool {
    case.child_by_field_name("value")
        .is_some_and(|value| operands(case).len() > 1 && is_constant(parsed, value))
}

fn switch_finding(parsed: &ParsedFile, switch: tree_sitter::Node<'_>) -> Option<Finding> {
    let body = switch.child_by_field_name("body")?;
    let count = named_children(body)
        .into_iter()
        .filter(|case| case.kind() == "switch_case" && is_constant_case(parsed, *case))
        .count();
    if count < DISPATCH_CASE_MINIMUM {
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

fn record_subject(counts: &mut Vec<(String, usize)>, subject: String) {
    match counts.iter_mut().find(|(seen, _)| *seen == subject) {
        Some((_, count)) => *count += 1,
        None => counts.push((subject, 1)),
    }
}

fn subject_counts(parsed: &ParsedFile, branches: &[tree_sitter::Node<'_>]) -> Vec<(String, usize)> {
    let mut counts: Vec<(String, usize)> = Vec::new();
    for condition in branches
        .iter()
        .filter_map(|branch| branch.child_by_field_name("condition"))
    {
        if let Some(subject) = branch_subject(parsed, condition) {
            record_subject(&mut counts, subject);
        }
    }
    counts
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
    if maximum < DISPATCH_CASE_MINIMUM {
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
        if branches.len() + 1 < DISPATCH_CASE_MINIMUM {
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
        if branches.len() >= DISPATCH_CASE_MINIMUM {
            findings.extend(chain_finding(parsed, head, &branches));
        }
    }
    findings
}

fn if_chain_findings(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language == Language::Rust {
        let if_nodes = parsed.nodes_of(&["if_expression"]);
        return if if_nodes.len() < DISPATCH_CASE_MINIMUM {
            Vec::new()
        } else {
            general_chain_findings(parsed, &if_nodes)
        };
    }
    let if_nodes = parsed.nodes_of(&["if_statement"]);
    if parsed.language == Language::Python {
        if parsed.nodes_of(&["elif_clause"]).len() < DISPATCH_CASE_MINIMUM - 1 {
            return Vec::new();
        }
        return python_chain_findings(parsed, &if_nodes);
    }
    if if_nodes.len() < DISPATCH_CASE_MINIMUM || parsed.nodes_of(&["else_clause"]).len() < DISPATCH_CASE_MINIMUM - 1 {
        return Vec::new();
    }
    general_chain_findings(parsed, &if_nodes)
}

fn check_dispatch_chains(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = if_chain_findings(parsed);
    if parsed.language.is_script() {
        findings.extend(
            parsed
                .nodes_of(&["switch_statement"])
                .into_iter()
                .filter_map(|switch| switch_finding(parsed, switch)),
        );
    }
    findings
}
