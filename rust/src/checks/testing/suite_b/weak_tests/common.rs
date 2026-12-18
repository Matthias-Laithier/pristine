use std::borrow::Cow;

use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::callee_of;
use crate::syntax::{ParsedFile, line_of};

pub(super) const CHECK_ID: &str = "TEST-7";
const WEAK_FIX: &str = "assert the expected value or contract invariant instead of bare existence or truthiness — do NOT add dummy/tautological assertions like assert True or assert x == x";
const MOCK_ONLY_FIX: &str = "assert observable return values, outputs, or state instead of only mock interactions — do NOT add dummy assertions to silence this";
const GUARDED_FIX: &str =
    "add an unconditional assertion so the test cannot pass silently when the branch or loop is skipped";
const NUMBER_PREFIXES: &[(&str, u32)] = &[("0x", 16), ("0X", 16), ("0b", 2), ("0B", 2), ("0o", 8), ("0O", 8)];
pub(super) const PY_EMPTY_FIX: &str = "assert observable outputs, state transitions, or expected errors";
pub(super) const SCRIPT_EMPTY_FIX: &str = "assert observable outputs, state transitions, or thrown errors";

#[derive(Clone, Copy)]
pub(super) enum Weakness {
    Empty,
    Existence,
    Mock,
    Guarded,
}

impl Weakness {
    pub(super) fn severity(self) -> Severity {
        match self {
            Self::Empty => Severity::Error,
            _ => Severity::Warning,
        }
    }

    pub(super) fn message(self, subject: Option<&str>, empty_fix: &str) -> String {
        let subject = subject.map_or_else(|| "test".to_string(), |name| format!("test '{name}'"));
        match self {
            Self::Empty => format!("{subject} has no assertions; {empty_fix}"),
            Self::Existence => format!("{subject} only asserts existence or truthiness; {WEAK_FIX}"),
            Self::Mock => format!("{subject} only asserts mock calls; {MOCK_ONLY_FIX}"),
            Self::Guarded => format!("{subject} guards every assertion inside a conditional or loop; {GUARDED_FIX}"),
        }
    }
}

pub(super) fn finding(parsed: &ParsedFile, node: Node<'_>, severity: Severity, message: impl Into<String>) -> Finding {
    Finding::code(parsed.path.clone(), line_of(node), CHECK_ID, severity, message)
}

pub(super) fn fast_callee<'a>(parsed: &'a ParsedFile, call: Node<'_>) -> Cow<'a, str> {
    callee_of(&parsed.text, call)
}

pub(super) fn has_identifier(text: &str, name: &str) -> bool {
    let bytes = text.as_bytes();
    text.match_indices(name).any(|(index, _)| {
        let end = index + name.len();
        let identifier = |byte: u8| byte == b'_' || byte == b'$' || byte.is_ascii_alphanumeric() || byte >= 0x80;
        (index == 0 || !identifier(bytes[index - 1])) && (end == bytes.len() || !identifier(bytes[end]))
    })
}

pub(super) fn recorded<T>(entries: &FxHashMap<usize, Vec<T>>, id: usize) -> &[T] {
    entries.get(&id).map_or(&[], Vec::as_slice)
}

fn python_integer(node: Option<Node<'_>>, parsed: &ParsedFile) -> Option<i128> {
    let integer = node.filter(|node| node.kind() == "integer")?;
    let digits: String = parsed
        .node_text(integer)
        .chars()
        .filter(|character| *character != '_')
        .collect();
    let (negative, unsigned) = match digits.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, digits.as_str()),
    };
    let unsigned = unsigned.strip_prefix('+').unwrap_or(unsigned);
    let (radix, body) = NUMBER_PREFIXES
        .iter()
        .find_map(|(prefix, radix)| unsigned.strip_prefix(prefix).map(|rest| (*radix, rest)))
        .unwrap_or((10, unsigned));
    let invalid = body.is_empty()
        || (radix == 10 && body.len() > 1 && body.starts_with('0') && body.bytes().any(|digit| digit != b'0'));
    let value = i128::from_str_radix(body, radix).ok().filter(|_| !invalid)?;
    match negative {
        true => value.checked_neg(),
        false => Some(value),
    }
}

fn is_nonempty_call(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let (Some(function), Some(arguments)) = (
        node.child_by_field_name("function"),
        node.child_by_field_name("arguments"),
    ) else {
        return false;
    };
    let name = parsed.node_text(function);
    if matches!(name, "enumerate" | "reversed") {
        return arguments
            .named_child(0)
            .is_some_and(|first| is_nonempty_iterable(parsed, Some(first)));
    }
    if name != "range" {
        return false;
    }
    match arguments.named_child_count() {
        1 => python_integer(arguments.named_child(0), parsed).is_some_and(|value| value > 0),
        2 => python_integer(arguments.named_child(0), parsed)
            .zip(python_integer(arguments.named_child(1), parsed))
            .is_some_and(|(start, stop)| stop > start),
        _ => false,
    }
}

fn is_nonempty_iterable(parsed: &ParsedFile, node: Option<Node<'_>>) -> bool {
    let Some(node) = node else {
        return false;
    };
    match node.kind() {
        "parenthesized_expression" if node.named_child_count() == 1 => {
            is_nonempty_iterable(parsed, node.named_child(0))
        }
        "tuple" | "list" | "set" | "dictionary" | "array" => node.named_child_count() > 0,
        "call" => is_nonempty_call(parsed, node),
        _ => false,
    }
}

fn is_effective_guard(parsed: &ParsedFile, parent: Node<'_>, guard_kinds: &[&str]) -> bool {
    if !guard_kinds.contains(&parent.kind()) {
        return false;
    }
    !(matches!(parent.kind(), "for_statement" | "for_in_statement")
        && is_nonempty_iterable(parsed, parent.child_by_field_name("right")))
}

pub(super) fn is_guarded(parsed: &ParsedFile, node: Node<'_>, owner_id: usize, guard_kinds: &[&str]) -> bool {
    let mut parent = node.parent();
    while let Some(current) = parent {
        if current.id() == owner_id {
            break;
        }
        if is_effective_guard(parsed, current, guard_kinds) {
            return true;
        }
        parent = current.parent();
    }
    false
}
