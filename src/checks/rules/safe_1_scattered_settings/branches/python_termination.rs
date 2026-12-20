use super::find_clause;
use super::{EARLY_EXIT_KINDS, PY_EXCEPT_KINDS, PY_JUMP_STOPS, PY_TERMINATING};
use crate::syntax::named_children;
use crate::syntax::parsing::owned_nodes;
use tree_sitter::Node;
fn has_early_exit(node: Node<'_>, stops: &[&str]) -> bool {
    owned_nodes(node, stops)
        .into_iter()
        .any(|node| EARLY_EXIT_KINDS.contains(&node.kind()))
}
fn py_if_terminates(if_stmt: Node<'_>) -> bool {
    let Some(else_clause) = find_clause(if_stmt, "else_clause") else {
        return false;
    };
    let mut bodies = vec![if_stmt.child_by_field_name("consequence")];
    bodies.extend(
        named_children(if_stmt)
            .into_iter()
            .filter(|child| child.kind() == "elif_clause")
            .map(|child| child.child_by_field_name("consequence")),
    );
    bodies.push(else_clause.child_by_field_name("body"));
    bodies.into_iter().all(py_block_terminates)
}
fn py_try_terminates(try_stmt: Node<'_>) -> bool {
    if let Some(finally) = find_clause(try_stmt, "finally_clause") {
        if py_block_terminates(py_handler_block(finally)) {
            return true;
        }
        if has_early_exit(finally, PY_JUMP_STOPS) {
            return false;
        }
    }
    let else_clause = find_clause(try_stmt, "else_clause");
    let normal_ok = py_block_terminates(try_stmt.child_by_field_name("body"))
        || else_clause.is_some_and(|clause| py_block_terminates(clause.child_by_field_name("body")));
    let handlers: Vec<Node<'_>> = named_children(try_stmt)
        .into_iter()
        .filter(|child| PY_EXCEPT_KINDS.contains(&child.kind()))
        .collect();
    normal_ok
        && handlers
            .into_iter()
            .all(|handler| py_block_terminates(py_handler_block(handler)))
}
pub fn py_block_terminates(block: Option<Node<'_>>) -> bool {
    let Some(block) = block else {
        return false;
    };
    if has_early_exit(block, PY_JUMP_STOPS) {
        return false;
    }
    let last = named_children(block)
        .into_iter()
        .rev()
        .find(|child| child.kind() != "comment");
    let Some(last) = last else {
        return false;
    };
    if last.kind() == "if_statement" {
        return py_if_terminates(last);
    }
    if last.kind() == "try_statement" {
        return py_try_terminates(last);
    }
    PY_TERMINATING.contains(&last.kind())
}
pub fn py_handler_block(clause: Node<'_>) -> Option<Node<'_>> {
    find_clause(clause, "block")
}
pub(super) fn py_try_handlers_terminate(try_stmt: Node<'_>) -> bool {
    named_children(try_stmt)
        .into_iter()
        .filter(|child| PY_EXCEPT_KINDS.contains(&child.kind()))
        .all(|handler| py_block_terminates(py_handler_block(handler)))
}
pub fn py_finally_has_jump(try_stmt: Node<'_>) -> bool {
    find_clause(try_stmt, "finally_clause").is_some_and(|finally| has_early_exit(finally, PY_JUMP_STOPS))
}
