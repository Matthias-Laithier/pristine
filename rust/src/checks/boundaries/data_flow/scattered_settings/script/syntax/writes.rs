use super::super::model::{SCRIPT_ASSIGN_KINDS, WRITE_PATTERN_KINDS};
use crate::checks::boundaries::data_flow::scattered_settings::shared::ancestors;
use tree_sitter::Node;

fn update_or_delete(parent: Node<'_>, node: Node<'_>) -> bool {
    parent.kind() == "update_expression"
        || (parent.kind() == "unary_expression" && parsed_operator_is_delete(parent, node))
}

fn is_write_pattern(kind: &str) -> bool {
    WRITE_PATTERN_KINDS.split(' ').any(|candidate| kind == candidate)
}

pub(super) fn is_script_write(node: Node<'_>) -> bool {
    let mut unwrapped = node;
    loop {
        let Some(parent) = unwrapped.parent() else {
            return false;
        };
        if parent.kind() == "parenthesized_expression" {
            unwrapped = parent;
            continue;
        }
        if update_or_delete(parent, unwrapped) {
            return true;
        }
        break;
    }
    let mut current = node;
    loop {
        let Some(ancestor) = current.parent() else {
            return false;
        };
        if !is_write_pattern(ancestor.kind()) {
            return SCRIPT_ASSIGN_KINDS.contains(&ancestor.kind())
                && ancestor.child_by_field_name("left") == Some(current);
        }
        if ancestor.kind() == "assignment_pattern" && ancestor.child_by_field_name("left") != Some(current) {
            return false;
        }
        current = ancestor;
    }
}

fn parsed_operator_is_delete(parent: Node<'_>, _node: Node<'_>) -> bool {
    parent
        .child_by_field_name("operator")
        .is_some_and(|operator| operator.kind() == "delete")
}

pub(super) fn is_method_callee(node: Node<'_>) -> bool {
    node.kind() == "member_expression"
        && node.parent().is_some_and(|parent| {
            parent.kind() == "call_expression" && parent.child_by_field_name("function") == Some(node)
        })
}

pub(super) fn is_in_type_query(node: Node<'_>) -> bool {
    ancestors(node)
        .into_iter()
        .any(|ancestor| ancestor.kind() == "type_query")
}
