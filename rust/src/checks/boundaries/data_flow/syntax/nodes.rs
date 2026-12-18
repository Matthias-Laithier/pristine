use tree_sitter::Node;

use crate::syntax::{ParsedFile, named_children};

pub const PY_COMMENT: &str = "comment";
pub const SCRIPT_COMMENT_KINDS: &[&str] = &["comment", "line_comment", "block_comment"];

pub fn assignment_statement(stmt: Node<'_>) -> Option<Node<'_>> {
    let assign = if stmt.kind() == "expression_statement" && stmt.named_child_count() > 0 {
        stmt.named_child(0)?
    } else {
        stmt
    };
    (assign.kind() == "assignment").then_some(assign)
}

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

pub fn spread_children<'tree>(
    node: Node<'tree>,
    kind: &str,
    first: fn(Node<'tree>) -> Option<Node<'tree>>,
) -> Vec<Node<'tree>> {
    named_children(node)
        .into_iter()
        .filter(|child| child.kind() == kind)
        .filter_map(first)
        .collect()
}

pub fn has_test_attribute(parsed: &ParsedFile, item: Node<'_>, is_test: fn(&str) -> bool) -> bool {
    let mut sibling = item.prev_named_sibling();
    while let Some(attribute) = sibling {
        if attribute.kind() == "attribute_item" && is_test(parsed.node_text(attribute)) {
            return true;
        }
        if !matches!(attribute.kind(), "attribute_item" | "line_comment" | "block_comment") {
            return false;
        }
        sibling = attribute.prev_named_sibling();
    }
    false
}

pub fn in_rust_test_scope(parsed: &ParsedFile, node: Node<'_>, is_test: fn(&str) -> bool) -> bool {
    if parsed.is_test {
        return true;
    }
    let mut current = Some(node);
    while let Some(item) = current {
        if matches!(item.kind(), "mod_item" | "function_item") && has_test_attribute(parsed, item, is_test) {
            return true;
        }
        current = item.parent();
    }
    false
}

pub fn first_named_child(node: Node<'_>) -> Option<Node<'_>> {
    node.named_child(0)
}

pub fn unwrap_nodes<'tree>(
    mut node: Option<Node<'tree>>,
    kinds: &[&str],
    first: fn(Node<'tree>) -> Option<Node<'tree>>,
    preserve_empty: bool,
) -> Option<Node<'tree>> {
    while let Some(current) = node {
        if !kinds.contains(&current.kind()) || (preserve_empty && current.named_child_count() == 0) {
            return Some(current);
        }
        match first(current) {
            Some(inner) => node = Some(inner),
            None if preserve_empty => return Some(current),
            None => return None,
        }
    }
    None
}

pub fn unwrap_parens<'a>(node: Option<Node<'a>>) -> Option<Node<'a>> {
    unwrap_nodes(node, &["parenthesized_expression"], py_first_non_comment, true)
}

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

pub fn has_unnamed_operator(node: Node<'_>, operators: &[&str]) -> bool {
    (0..node.child_count()).any(|index| {
        node.child(index)
            .is_some_and(|child| !child.is_named() && operators.contains(&child.kind()))
    })
}
