use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::{BRANCH_DEPTH, CHAIN_DEPTH, TERNARY_MSG, line_finding};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{ParsedFile, line_of};

fn ternary_depth(node: Node<'_>, kind: &str) -> usize {
    let mut depth = 1;
    let mut current = node.parent();
    while let Some(parent) = current {
        if parent.kind() == kind {
            depth += 1;
        } else if parent.kind() != "parenthesized_expression" {
            break;
        }
        current = parent.parent();
    }
    depth
}

fn unwrap_parent<'a>(node: Node<'a>) -> (Node<'a>, Option<Node<'a>>) {
    let mut child = node;
    let mut parent = node.parent();
    while let Some(parent_node) = parent {
        if parent_node.kind() != "parenthesized_expression" {
            break;
        }
        child = parent_node;
        parent = child.parent();
    }
    (child, parent)
}

pub(super) fn check_nested_ternary(
    parsed: &ParsedFile,
    node: Node<'_>,
    kind: &str,
    in_branch: impl Fn(Node<'_>, Node<'_>) -> Option<bool>,
    reported: &mut FxHashSet<usize>,
    findings: &mut Vec<Finding>,
) {
    let (child, Some(parent)) = unwrap_parent(node) else {
        return;
    };
    if parent.kind() != kind {
        return;
    }
    let Some(is_branch) = in_branch(parent, child) else {
        return;
    };
    let limit = if is_branch { BRANCH_DEPTH } else { CHAIN_DEPTH };
    let line = line_of(node);
    if ternary_depth(node, kind) >= limit && reported.insert(line) {
        findings.push(line_finding(parsed, line, Severity::Warning, TERNARY_MSG));
    }
}
