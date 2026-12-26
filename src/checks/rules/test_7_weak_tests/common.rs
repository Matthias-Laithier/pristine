use std::borrow::Cow;

use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::callee_of;
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::kinds::{kind_id_for, kind_name};
use crate::syntax::{Language, ParsedFile, line_of};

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
    let integer = node.filter(|node| kind_name(parsed.language, node.kind_id()) == "integer")?;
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
    let fields = field_ids(parsed.language);
    let (Some(function), Some(arguments)) = (
        child_by_field_id(node, fields.function),
        child_by_field_id(node, fields.arguments),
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
    match kind_name(parsed.language, node.kind_id()) {
        "parenthesized_expression" if node.named_child_count() == 1 => {
            is_nonempty_iterable(parsed, node.named_child(0))
        }
        "tuple" | "list" | "set" | "dictionary" | "array" => node.named_child_count() > 0,
        "call" => is_nonempty_call(parsed, node),
        _ => false,
    }
}

pub(super) struct GuardIds {
    if_stmt: u16,
    for_stmt: u16,
    for_in_stmt: u16,
    while_stmt: u16,
    do_stmt: u16,
}

impl GuardIds {
    pub(super) fn load(language: Language) -> Self {
        Self {
            if_stmt: kind_id_for(language, "if_statement"),
            for_stmt: kind_id_for(language, "for_statement"),
            for_in_stmt: kind_id_for(language, "for_in_statement"),
            while_stmt: kind_id_for(language, "while_statement"),
            do_stmt: kind_id_for(language, "do_statement"),
        }
    }

    pub(super) fn is_effective_guard(&self, parsed: &ParsedFile, node: Node<'_>, include_do: bool) -> bool {
        let kind = node.kind_id();
        let is_for = kind == self.for_stmt || (include_do && kind == self.for_in_stmt);
        let is_guard =
            kind == self.if_stmt || kind == self.while_stmt || is_for || (include_do && kind == self.do_stmt);
        if !is_guard {
            return false;
        }
        !(is_for && is_nonempty_iterable(parsed, child_by_field_id(node, field_ids(parsed.language).right)))
    }
}
