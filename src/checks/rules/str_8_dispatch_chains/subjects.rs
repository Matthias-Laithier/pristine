use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::Node;

use crate::syntax::{COMMENT_KINDS, Language, ParsedFile, named_children};

pub(super) const CHECK_ID: &str = "STR-8";
pub(super) const CASE_MINIMUM: usize = 3;
pub(super) const SUBJECT_PREVIEW_LENGTH: usize = 40;
pub(super) const CHAIN_FIX: &str =
    "replace it with a dict literal mapping each value to its handler, owned by this module, raising on unknown values";
pub(super) const RUST_CHAIN_FIX: &str =
    "replace it with a match expression with one arm per value and a wildcard arm for unknown values";
pub(super) const SWITCH_FIX: &str =
    "prefer a dict literal mapping each value to its handler, owned by this module, raising on unknown values";

const EQUALITY_OPERATORS: &[&str] = &["==", "===", "is"];
const DISJUNCTION_OPERATORS: &[&str] = &["||", "or"];
const COMPARISON_KINDS: &[&str] = &["binary_expression", "comparison_operator"];
const DISJUNCTION_KINDS: &[&str] = &["binary_expression", "boolean_operator"];
const CONSTANT_PATTERN: &str =
    r#"-?\s*\d[\w.]*|"(?:[^"\\$]|\\.)*"|'(?:[^'\\$]|\\.)*'|`[^`$]*`|(?:\w+\.)*(?:[A-Z]\w*\.\w+|[A-Z][A-Z0-9_]+)"#;

static CONSTANT: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(&format!("^(?:{CONSTANT_PATTERN})$")).ok());

pub(super) fn operands(node: Node<'_>) -> Vec<Node<'_>> {
    named_children(node)
        .into_iter()
        .filter(|child| !COMMENT_KINDS.contains(&child.kind()))
        .collect()
}

pub(super) fn ungrouped(mut node: Node<'_>) -> Node<'_> {
    while node.kind() == "parenthesized_expression" {
        let inner = operands(node);
        if inner.len() != 1 {
            break;
        }
        node = inner[0];
    }
    node
}

pub(super) fn is_constant(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let text = parsed.node_text(ungrouped(node)).trim();
    let constant = |candidate: &str| CONSTANT.as_ref().is_some_and(|regex| regex.is_match(candidate));
    constant(text) || (parsed.language == Language::Rust && text.contains("::") && constant(&text.replace("::", ".")))
}

pub(super) fn is_operation(node: Node<'_>, kinds: &[&str], operators: &[&str]) -> bool {
    if !kinds.contains(&node.kind()) {
        return false;
    }
    let mut saw_operator = false;
    let mut cursor = node.walk();
    for child in node.children(&mut cursor).filter(|child| !child.is_named()) {
        saw_operator = true;
        if !operators.contains(&child.kind()) {
            return false;
        }
    }
    saw_operator
}

fn comparison_subject(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    let sides = operands(node);
    let [first, second] = sides.as_slice() else {
        return None;
    };
    let first_constant = is_constant(parsed, *first);
    if first_constant == is_constant(parsed, *second) {
        return None;
    }
    let text = parsed.node_text(if first_constant { *second } else { *first });
    let subject = text.split_whitespace().collect::<Vec<_>>().join(" ");
    (!subject.starts_with("typeof ")).then_some(subject)
}

pub(super) fn branch_subject(parsed: &ParsedFile, condition: Node<'_>) -> Option<String> {
    let node = ungrouped(condition);
    if is_operation(node, DISJUNCTION_KINDS, DISJUNCTION_OPERATORS) {
        let mut subjects = operands(node).into_iter().map(|side| branch_subject(parsed, side));
        let first = subjects.next()?;
        return subjects.all(|subject| subject == first).then_some(first).flatten();
    }
    if !is_operation(node, COMPARISON_KINDS, EQUALITY_OPERATORS) {
        return None;
    }
    comparison_subject(parsed, node)
}

pub(super) fn is_constant_case(parsed: &ParsedFile, case: Node<'_>) -> bool {
    case.child_by_field_name("value")
        .is_some_and(|value| operands(case).len() > 1 && is_constant(parsed, value))
}

fn record_subject(counts: &mut Vec<(String, usize)>, subject: String) {
    match counts.iter_mut().find(|(seen, _)| *seen == subject) {
        Some((_, count)) => *count += 1,
        None => counts.push((subject, 1)),
    }
}

pub(super) fn subject_counts(parsed: &ParsedFile, branches: &[Node<'_>]) -> Vec<(String, usize)> {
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
