use super::super::{
    BREAK_KIND, CONTINUE_KIND, JS_BREAK_STOPS, JS_TERMINATING, SCRIPT_COMMENT_KINDS, has_prior_jump, js_loop_stops,
};
use crate::checks::boundaries::data_flow::common::first_non_comment_child as js_first_non_comment;
use crate::syntax::named_children;
use tree_sitter::Node;

fn js_last_non_comment(node: Node<'_>) -> Option<Node<'_>> {
    named_children(node)
        .into_iter()
        .rev()
        .find(|child| !SCRIPT_COMMENT_KINDS.contains(&child.kind()))
}

pub(crate) fn js_has_uncaptured_jump(node: Node<'_>, before_byte: Option<usize>, ignore_break: bool) -> bool {
    if !ignore_break && has_prior_jump(node, before_byte.unwrap_or(usize::MAX), JS_BREAK_STOPS, BREAK_KIND) {
        return true;
    }
    has_prior_jump(node, before_byte.unwrap_or(usize::MAX), js_loop_stops(), CONTINUE_KIND)
}

fn js_clause_body(node: Node<'_>) -> Option<Node<'_>> {
    node.child_by_field_name("body").or_else(|| js_first_non_comment(node))
}

fn js_try_exits(try_stmt: Node<'_>, allow_break: bool) -> bool {
    if let Some(finally) = try_stmt.child_by_field_name("finalizer") {
        if js_exits(js_clause_body(finally), allow_break) {
            return true;
        }
        if js_has_uncaptured_jump(finally, None, allow_break) {
            return false;
        }
    }
    let handler = try_stmt.child_by_field_name("handler");
    let body_ok = js_exits(try_stmt.child_by_field_name("body"), allow_break);
    body_ok
        && (handler.is_none()
            || js_exits(
                handler.and_then(|handler| handler.child_by_field_name("body")),
                allow_break,
            ))
}

pub(crate) fn js_exits(body: Option<Node<'_>>, allow_break: bool) -> bool {
    let Some(body) = body else {
        return false;
    };
    if JS_TERMINATING.contains(&body.kind()) || (allow_break && body.kind() == "break_statement") {
        return true;
    }
    if body.kind() == "else_clause" {
        return js_exits(js_first_non_comment(body), allow_break);
    }
    if body.kind() == "if_statement" {
        let alternative = body.child_by_field_name("alternative");
        return alternative.is_some_and(|alternative| {
            js_exits(body.child_by_field_name("consequence"), allow_break) && js_exits(Some(alternative), allow_break)
        });
    }
    if body.kind() == "try_statement" {
        return js_try_exits(body, allow_break);
    }
    matches!(body.kind(), "statement_block" | "switch_case" | "switch_default")
        && body.named_child_count() > 0
        && (allow_break || !js_has_uncaptured_jump(body, None, false))
        && js_exits(js_last_non_comment(body), allow_break)
}

pub fn js_body_terminates(body: Option<Node<'_>>) -> bool {
    js_exits(body, false)
}

pub(crate) fn js_try_handlers_terminate(try_stmt: Node<'_>) -> bool {
    try_stmt
        .child_by_field_name("handler")
        .is_none_or(|handler| js_body_terminates(handler.child_by_field_name("body")))
}

pub fn js_finally_has_jump(try_stmt: Node<'_>) -> bool {
    try_stmt
        .child_by_field_name("finalizer")
        .is_some_and(|finally| js_has_uncaptured_jump(finally, None, false))
}
