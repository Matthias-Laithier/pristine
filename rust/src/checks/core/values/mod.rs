pub mod global_mutation;
pub mod model_settings_literals;
pub mod naive_datetimes;
pub mod type_escapes;

#[cfg(test)]
mod tests;

use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::checks::definitions::FileCheck;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::typed_subtree_nodes;
use crate::syntax::{ParsedFile, node_text};

pub const FILE_CHECKS: &[FileCheck] = &[
    global_mutation::CHECK,
    model_settings_literals::CHECK,
    type_escapes::CHECK,
    naive_datetimes::CHECK,
];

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
