use tree_sitter::Node;

use crate::reports::findings::{Finding, Severity};
use crate::syntax::{ParsedFile, line_of};

pub(super) const CHECK_ID: &str = "TEST-8";

pub(super) fn finding(parsed: &ParsedFile, node: Node<'_>, severity: Severity, message: &'static str) -> Finding {
    Finding::code(parsed.path.clone(), line_of(node), CHECK_ID, severity, message)
}

pub(super) fn unwrap_expression<'tree>(mut node: Option<Node<'tree>>) -> Option<Node<'tree>> {
    while let Some(current) = node {
        if !matches!(current.kind(), "parenthesized_expression" | "await_expression") {
            return Some(current);
        }
        node = current.named_child(0);
    }
    node
}
