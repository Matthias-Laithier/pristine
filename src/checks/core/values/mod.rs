#[cfg(test)]
pub(crate) mod test_support;

use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::typed_subtree_nodes;
use crate::syntax::{ParsedFile, node_text};

pub fn finding(
    parsed: &ParsedFile,
    line: usize,
    check_id: &str,
    severity: Severity,
    message: impl Into<String>,
) -> Finding {
    Finding::code(&parsed.path, line, check_id, severity, message)
}

pub fn last_named_child(node: Node<'_>) -> Option<Node<'_>> {
    (0..node.named_child_count())
        .rev()
        .find_map(|index| node.named_child(index as u32))
}

pub fn scopes_of<'a>(node: Node<'a>, kinds: &[&str]) -> Vec<Node<'a>> {
    std::iter::successors(node.parent(), |current| current.parent())
        .filter(|ancestor| kinds.contains(&ancestor.kind()))
        .collect()
}

pub fn scope_of<'a>(node: Node<'a>, kinds: &[&str]) -> Option<Node<'a>> {
    std::iter::successors(node.parent(), |current| current.parent()).find(|ancestor| kinds.contains(&ancestor.kind()))
}

pub fn unwrapped<'a>(mut node: Node<'a>, kinds: &[&str]) -> Node<'a> {
    while kinds.contains(&node.kind()) {
        let Some(inner) = node.named_child(0) else {
            break;
        };
        node = inner;
    }
    node
}

pub fn unparenthesized(node: Option<Node<'_>>) -> Option<Node<'_>> {
    node.map(|node| unwrapped(node, &["parenthesized_expression"]))
}

pub fn is_name(text: &str, node: Option<Node<'_>>, name: &str) -> bool {
    unparenthesized(node).is_some_and(|node| node.kind() == "identifier" && node_text(text, node) == name)
}

pub fn has_operator(node: Node<'_>, operators: &[&str]) -> bool {
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .any(|child| !child.is_named() && operators.contains(&child.kind()))
}

pub fn text_at<'a>(text: &'a str, node: Option<Node<'_>>) -> Option<&'a str> {
    node.map(|node| node_text(text, node))
}

pub fn names_in<'a>(text: &'a str, node: Node<'_>) -> FxHashSet<&'a str> {
    typed_subtree_nodes(node, &["identifier"])
        .into_iter()
        .map(|each| node_text(text, each))
        .collect()
}

fn is_ident_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'$'
}

pub fn has_keyword(text: &str, keyword: &str) -> bool {
    let bytes = text.as_bytes();
    let len = keyword.len();
    text.match_indices(keyword).any(|(start, _)| {
        let before_ok = start == 0 || !is_ident_byte(bytes[start - 1]);
        let end = start + len;
        let after_ok = end == bytes.len() || !is_ident_byte(bytes[end]);
        before_ok && after_ok
    })
}
