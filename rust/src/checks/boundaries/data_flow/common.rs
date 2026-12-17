//! Shared syntax helpers for the data-flow boundary checks.

use std::borrow::Cow;

use tree_sitter::Node;

use crate::clients::literals::string_content;
use crate::syntax::{ParsedFile, named_children, node_text};

pub const PY_COMMENT: &str = "comment";
pub const SCRIPT_COMMENT_KINDS: &[&str] = &["comment", "line_comment", "block_comment"];

#[inline]
pub fn py_non_comment_children(node: Node<'_>) -> Vec<Node<'_>> {
    named_children(node)
        .into_iter()
        .filter(|child| child.kind() != PY_COMMENT)
        .collect()
}

#[inline]
pub fn py_first_non_comment(node: Node<'_>) -> Option<Node<'_>> {
    named_children(node)
        .into_iter()
        .find(|child| child.kind() != PY_COMMENT)
}

#[inline]
pub fn non_comment_children(node: Node<'_>) -> Vec<Node<'_>> {
    named_children(node)
        .into_iter()
        .filter(|child| !SCRIPT_COMMENT_KINDS.contains(&child.kind()))
        .collect()
}

#[inline]
pub fn first_non_comment_child(node: Node<'_>) -> Option<Node<'_>> {
    named_children(node)
        .into_iter()
        .find(|child| !SCRIPT_COMMENT_KINDS.contains(&child.kind()))
}

pub fn unwrap_parens<'a>(mut node: Option<Node<'a>>) -> Option<Node<'a>> {
    loop {
        let current = node?;
        if current.kind() != "parenthesized_expression" || current.named_child_count() == 0 {
            return Some(current);
        }
        match py_first_non_comment(current) {
            Some(inner) => node = Some(inner),
            None => return Some(current),
        }
    }
}

pub fn compact<'a>(text: &'a str) -> Cow<'a, str> {
    if text.bytes().any(|byte| matches!(byte, b' ' | b'\n' | b'\t' | b'\r')) {
        Cow::Owned(text.split_whitespace().collect())
    } else {
        Cow::Borrowed(text)
    }
}

pub fn compact_node<'a>(parsed: &'a ParsedFile, node: Option<Node<'_>>) -> Cow<'a, str> {
    compact(parsed.text_of(node).unwrap_or(""))
}

/// Python `dotted_name`: unparenthesized identifier/attribute chain, else "".
pub fn dotted_name(parsed: &ParsedFile, node: Option<Node<'_>>) -> String {
    let Some(inner) = unwrap_parens(node) else {
        return String::new();
    };
    if inner.kind() == "identifier" {
        return parsed.text_of(Some(inner)).unwrap_or("").to_string();
    }
    if inner.kind() == "attribute" {
        let object = dotted_name(parsed, inner.child_by_field_name("object"));
        let attribute = parsed.text_of(inner.child_by_field_name("attribute")).unwrap_or("");
        if !object.is_empty() && !attribute.is_empty() {
            return format!("{object}.{attribute}");
        }
    }
    String::new()
}

/// Static string literal text for a Python node, or None when not a plain string.
pub fn py_string_literal(parsed: &ParsedFile, node: Option<Node<'_>>) -> Option<String> {
    let node = node?;
    if node.kind() != "string" || node.named_child_count() > 0 {
        return None;
    }
    Some(parsed.node_text(node).trim_matches(['"', '\'']).to_string())
}

/// Script string literal text for a string or substitution-free template string.
pub fn script_string_literal(parsed: &ParsedFile, node: Option<Node<'_>>) -> Option<String> {
    let node = node?;
    if node.kind() == "string" {
        return string_content(parsed, Some(node));
    }
    if node.kind() == "template_string"
        && !named_children(node)
            .iter()
            .any(|child| child.kind() == "template_substitution")
    {
        return Some(parsed.node_text(node).trim_matches('`').to_string());
    }
    None
}

pub fn node_text_or<'a>(parsed: &'a ParsedFile, node: Node<'_>, fallback: &'a str) -> &'a str {
    let text = node_text(&parsed.text, node);
    if text.is_empty() { fallback } else { text }
}

pub fn split_tail(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(_, tail)| tail)
}
