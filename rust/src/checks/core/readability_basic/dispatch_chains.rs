use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{COMMENT_KINDS, IF_KINDS, Language, ParsedFile, children_by_field, line_of, named_children};

pub const CHECK_ID: &str = "STR-8";
const BINARY_ARITY: usize = 2;
const DISPATCH_CASE_MINIMUM: usize = 3;
const SUBJECT_PREVIEW_LENGTH: usize = 40;

const EQUALITY_OPERATORS: &[&str] = &["==", "===", "is"];
const DISJUNCTION_OPERATORS: &[&str] = &["||", "or"];
const COMPARISON_KINDS: &[&str] = &["binary_expression", "comparison_operator"];
const DISJUNCTION_KINDS: &[&str] = &["binary_expression", "boolean_operator"];
const EXEMPT_SUBJECT_PREFIXES: &[&str] = &["typeof "];

const CONSTANT_PATTERN: &str =
    r#"-?\s*\d[\w.]*|"(?:[^"\\$]|\\.)*"|'(?:[^'\\$]|\\.)*'|`[^`$]*`|(?:\w+\.)*(?:[A-Z]\w*\.\w+|[A-Z][A-Z0-9_]+)"#;

static CONSTANT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!("^(?:{CONSTANT_PATTERN})$")).expect("valid constant regex"));

const CHAIN_FIX: &str =
    "replace it with a dict literal mapping each value to its handler, owned by this module, raising on unknown values";
const SWITCH_FIX: &str =
    "prefer a dict literal mapping each value to its handler, owned by this module, raising on unknown values";

fn operands(node: Node<'_>) -> Vec<Node<'_>> {
    named_children(node)
        .into_iter()
        .filter(|child| !COMMENT_KINDS.contains(&child.kind()))
        .collect()
}

fn ungrouped(mut node: Node<'_>) -> Node<'_> {
    while node.kind() == "parenthesized_expression" {
        let inner = operands(node);
        if inner.len() != 1 {
            break;
        }
        node = inner[0];
    }
    node
}

fn is_constant(parsed: &ParsedFile, node: Node<'_>) -> bool {
    CONSTANT.is_match(parsed.node_text(ungrouped(node)).trim())
}

fn is_operation(node: Node<'_>, kinds: &[&str], operators: &[&str]) -> bool {
    if !kinds.contains(&node.kind()) {
        return false;
    }
    let mut saw_operator = false;
    for index in 0..node.child_count() {
        let Some(child) = node.child(index) else {
            continue;
        };
        if child.is_named() {
            continue;
        }
        saw_operator = true;
        if !operators.contains(&child.kind()) {
            return false;
        }
    }
    saw_operator
}

fn branch_subject(parsed: &ParsedFile, condition: Node<'_>) -> Option<String> {
    let node = ungrouped(condition);
    if is_operation(node, DISJUNCTION_KINDS, DISJUNCTION_OPERATORS) {
        let mut subjects: Vec<Option<String>> = Vec::new();
        for side in operands(node) {
            let subject = branch_subject(parsed, side);
            if !subjects.contains(&subject) {
                subjects.push(subject);
            }
            if subjects.len() > 1 {
                return None;
            }
        }
        return subjects.pop().flatten();
    }
    if !is_operation(node, COMPARISON_KINDS, EQUALITY_OPERATORS) {
        return None;
    }
    let sides = operands(node);
    if sides.len() != BINARY_ARITY {
        return None;
    }
    let first_constant = is_constant(parsed, sides[0]);
    let second_constant = is_constant(parsed, sides[1]);
    if first_constant == second_constant {
        return None;
    }
    let subject_node = if first_constant { sides[1] } else { sides[0] };
    let subject = parsed
        .node_text(subject_node)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if EXEMPT_SUBJECT_PREFIXES.iter().any(|prefix| subject.starts_with(prefix)) {
        return None;
    }
    Some(subject)
}

fn else_if_of(node: Node<'_>, has_field: bool) -> Option<Node<'_>> {
    let mut alternative = node.child_by_field_name("alternative");
    if alternative.is_none() && !has_field {
        for index in 0..node.child_count().saturating_sub(1) {
            if node.child(index).is_some_and(|child| child.kind() == "else") {
                alternative = node.child(index + 1);
                break;
            }
        }
    }
    let alternative = alternative?;
    if IF_KINDS.contains(&alternative.kind()) {
        return Some(alternative);
    }
    let inner = operands(alternative);
    if inner.len() == 1 && IF_KINDS.contains(&inner[0].kind()) {
        Some(inner[0])
    } else {
        None
    }
}

fn chain_finding(parsed: &ParsedFile, head: Node<'_>, branches: &[Node<'_>]) -> Option<Finding> {
    let mut counts: FxHashMap<String, usize> = FxHashMap::default();
    let mut order: Vec<String> = Vec::new();
    for branch in branches {
        let Some(condition) = branch.child_by_field_name("condition") else {
            continue;
        };
        let Some(subject) = branch_subject(parsed, condition) else {
            continue;
        };
        if !counts.contains_key(&subject) {
            order.push(subject.clone());
        }
        *counts.entry(subject).or_insert(0) += 1;
    }
    let maximum = counts.values().copied().max()?;
    if maximum < DISPATCH_CASE_MINIMUM {
        return None;
    }
    let subject = order
        .into_iter()
        .find(|subject| counts.get(subject).copied().unwrap_or(0) == maximum)?;
    let preview: String = subject.chars().take(SUBJECT_PREVIEW_LENGTH).collect();
    let message = format!("if/else-if chain compares '{preview}' to {maximum} constants; {CHAIN_FIX}");
    Some(Finding::code(
        &parsed.path,
        line_of(head),
        CHECK_ID,
        Severity::Error,
        message,
    ))
}

fn is_constant_case(parsed: &ParsedFile, case: Node<'_>) -> bool {
    let Some(value) = case.child_by_field_name("value") else {
        return false;
    };
    operands(case).len() > 1 && is_constant(parsed, value)
}

fn switch_finding(parsed: &ParsedFile, switch: Node<'_>) -> Option<Finding> {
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

fn python_chain_findings(parsed: &ParsedFile, if_nodes: &[Node<'_>]) -> Vec<Finding> {
    let mut findings = Vec::new();
    for &head in if_nodes {
        let elifs: Vec<Node<'_>> = children_by_field(head, "alternative")
            .into_iter()
            .filter(|child| child.kind() == "elif_clause")
            .collect();
        if elifs.len() + 1 < DISPATCH_CASE_MINIMUM {
            continue;
        }
        let mut branches = Vec::with_capacity(elifs.len() + 1);
        branches.push(head);
        branches.extend(elifs);
        if let Some(finding) = chain_finding(parsed, head, &branches) {
            findings.push(finding);
        }
    }
    findings
}

fn collect_branches<'a>(head: Node<'a>, next_if: &FxHashMap<usize, Node<'a>>, has_field: bool) -> Vec<Node<'a>> {
    let mut branches = Vec::new();
    let mut current = Some(head);
    while let Some(branch) = current {
        branches.push(branch);
        if !has_field {
            branches.extend(
                children_by_field(branch, "alternative")
                    .into_iter()
                    .filter(|child| child.kind() == "elif_clause"),
            );
        }
        current = next_if.get(&branch.start_byte()).copied();
    }
    branches
}

fn general_chain_findings(parsed: &ParsedFile, if_nodes: &[Node<'_>], has_field: bool) -> Vec<Finding> {
    let mut next_if: FxHashMap<usize, Node<'_>> = FxHashMap::default();
    let mut else_ifs: FxHashSet<usize> = FxHashSet::default();
    for &node in if_nodes {
        if let Some(alternative) = else_if_of(node, has_field) {
            next_if.insert(node.start_byte(), alternative);
            else_ifs.insert(alternative.start_byte());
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
        let branches = collect_branches(head, &next_if, has_field);
        if branches.len() < DISPATCH_CASE_MINIMUM {
            continue;
        }
        if let Some(finding) = chain_finding(parsed, head, &branches) {
            findings.push(finding);
        }
    }
    findings
}

fn if_chain_findings(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.has_kind("if_statement") {
        return Vec::new();
    }
    let if_nodes = parsed.nodes_of(&["if_statement"]);
    if parsed.language == Language::Python {
        if parsed.nodes_of(&["elif_clause"]).len() < DISPATCH_CASE_MINIMUM - 1 {
            return Vec::new();
        }
        return python_chain_findings(parsed, &if_nodes);
    }
    if parsed.language.is_script() {
        let else_clauses = parsed.nodes_of(&["else_clause"]).len();
        if if_nodes.len() < DISPATCH_CASE_MINIMUM || else_clauses < DISPATCH_CASE_MINIMUM - 1 {
            return Vec::new();
        }
        return general_chain_findings(parsed, &if_nodes, true);
    }
    general_chain_findings(parsed, &if_nodes, false)
}

fn check_dispatch_chains(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = if_chain_findings(parsed);
    if !parsed.language.is_script() {
        return findings;
    }
    for switch in parsed.nodes_of(&["switch_statement"]) {
        if let Some(finding) = switch_finding(parsed, switch) {
            findings.push(finding);
        }
    }
    findings
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Value Dispatch",
    summary: "Dispatch on 3+ constants: if/else-if chain (error), JS/TS switch (warning).",
    languages: CheckLanguages::All,
    run: check_dispatch_chains,
};
