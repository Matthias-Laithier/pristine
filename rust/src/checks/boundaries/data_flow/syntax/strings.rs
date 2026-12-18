use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::Node;

use crate::clients::literals::string_content;
use crate::syntax::{ParsedFile, named_children, node_text};

pub fn py_string_literal(parsed: &ParsedFile, node: Option<Node<'_>>) -> Option<String> {
    let node = node?;
    if node.kind() != "string" || node.named_child_count() > 0 {
        return None;
    }
    Some(parsed.node_text(node).trim_matches(['"', '\'']).to_string())
}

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

pub fn mentions(name: &str, hints: &[&str]) -> bool {
    hints.iter().any(|hint| {
        let needle = hint.as_bytes();
        name.as_bytes()
            .windows(needle.len())
            .any(|window| window.eq_ignore_ascii_case(needle))
    })
}

pub fn regex_matches(pattern: &LazyLock<Option<Regex>>, text: &str) -> bool {
    pattern.as_ref().is_some_and(|pattern| pattern.is_match(text))
}
