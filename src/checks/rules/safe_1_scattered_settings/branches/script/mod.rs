mod termination;

use super::{
    ExpiryRange, JS_BODY_BRANCHES, JS_SHORT_CIRCUIT_OPS, JS_SWITCH_ARMS, JS_TERMINATING, SkipRanges, ancestors,
    enclosing_try_clause_end, terminating_expiry_and_skips,
};
use crate::checks::boundaries::data_flow::common::first_non_comment_child as js_first_non_comment;
use crate::clients::script_calls::VAR_SCOPES;
use crate::syntax::FUNCTION_KINDS;
use crate::syntax::parsing::owned_nodes;
pub use termination::{js_body_terminates, js_finally_has_jump};
pub(crate) use termination::{js_exits, js_has_uncaptured_jump, js_try_handlers_terminate};
use tree_sitter::Node;

fn in_nested_closure(node: Node<'_>, owner: Node<'_>) -> bool {
    ancestors(node)
        .take_while(|ancestor| *ancestor != owner)
        .any(|ancestor| VAR_SCOPES.contains(&ancestor.kind()))
}

fn js_binary_branch(ancestor: Node<'_>, byte: usize) -> Option<Node<'_>> {
    let right = ancestor.child_by_field_name("right")?;
    let in_right = right.start_byte() <= byte && byte <= right.end_byte();
    let short_circuit = ancestor
        .child_by_field_name("operator")
        .is_some_and(|operator| JS_SHORT_CIRCUIT_OPS.contains(&operator.kind()));
    (in_right && short_circuit).then_some(right)
}

fn js_expr_branch(ancestor: Node<'_>, byte: usize) -> Option<Node<'_>> {
    if ancestor.kind() == "binary_expression" {
        return js_binary_branch(ancestor, byte);
    }
    ["consequence", "alternative"].into_iter().find_map(|field| {
        ancestor
            .child_by_field_name(field)
            .filter(|arm| arm.start_byte() <= byte && byte <= arm.end_byte())
    })
}

fn js_body_of(ancestor: Node<'_>) -> Option<Node<'_>> {
    ancestor.child_by_field_name(if ancestor.kind() == "if_statement" {
        "consequence"
    } else {
        "body"
    })
}

fn js_increment(ancestor: Node<'_>) -> Option<Node<'_>> {
    if ancestor.kind() != "for_statement" {
        return None;
    }
    ancestor.child_by_field_name("increment")
}

pub fn js_branch_node(ancestor: Node<'_>, byte: usize) -> Option<Node<'_>> {
    match ancestor.kind() {
        "else_clause" => Some(js_first_non_comment(ancestor).unwrap_or(ancestor)),
        kind if JS_SWITCH_ARMS.contains(&kind) => Some(ancestor),
        "binary_expression" | "ternary_expression" => js_expr_branch(ancestor, byte),
        kind if JS_BODY_BRANCHES.contains(&kind) || matches!(kind, "if_statement" | "try_statement") => {
            if let Some(body) = js_body_of(ancestor)
                && body.start_byte() <= byte
                && byte <= body.end_byte()
            {
                return Some(body);
            }
            js_increment(ancestor).filter(|increment| increment.start_byte() <= byte && byte <= increment.end_byte())
        }
        _ => None,
    }
}

pub fn js_try_skips(ancestor: Node<'_>, include_handler: bool) -> SkipRanges {
    let fields: &[&str] = if include_handler {
        &["handler", "finalizer"]
    } else {
        &["finalizer"]
    };
    fields
        .iter()
        .filter_map(|field| ancestor.child_by_field_name(field))
        .map(|child| (child.start_byte(), child.end_byte()))
        .collect()
}

pub fn js_can_cap_branch(ancestor: Node<'_>, branch: Node<'_>, clear_byte: usize, owner: Node<'_>) -> bool {
    ancestor.kind() != "try_statement"
        && enclosing_try_clause_end(branch, owner, VAR_SCOPES, "finally_clause").is_none()
        && !js_has_uncaptured_jump(branch, Some(clear_byte), false)
}

pub fn js_closure_can_cap(node: Node<'_>, closure: Node<'_>) -> bool {
    enclosing_try_clause_end(node, closure, VAR_SCOPES, "finally_clause").is_none()
        && !owned_nodes(closure, VAR_SCOPES)
            .into_iter()
            .any(|child| JS_TERMINATING.contains(&child.kind()))
}

fn js_sibling_skip(ancestor: Node<'_>, branch: Option<Node<'_>>) -> Option<(usize, usize)> {
    if matches!(ancestor.kind(), "if_statement" | "ternary_expression")
        && let Some(branch) = branch
        && ancestor.child_by_field_name("consequence") == Some(branch)
        && branch.end_byte() < ancestor.end_byte()
    {
        return Some((branch.end_byte(), ancestor.end_byte()));
    }
    if JS_SWITCH_ARMS.contains(&ancestor.kind())
        && let Some(parent) = ancestor.parent()
        && ancestor.end_byte() < parent.end_byte()
        && js_exits(Some(ancestor), true)
    {
        return Some((ancestor.end_byte(), parent.end_byte()));
    }
    None
}

fn js_terminating_step(branch: Option<Node<'_>>, owner: Node<'_>, in_closure: bool) -> (ExpiryRange, SkipRanges) {
    let Some(branch) = branch.filter(|branch| !in_closure && js_body_terminates(Some(*branch))) else {
        return (None, Vec::new());
    };
    terminating_expiry_and_skips(
        branch,
        owner,
        VAR_SCOPES,
        js_try_handlers_terminate,
        js_finally_has_jump,
    )
}

pub fn script_event_order(node: Node<'_>) -> (i64, i64) {
    match node.kind() {
        kind if FUNCTION_KINDS.contains(&kind) => (node.start_byte() as i64, -(node.end_byte() as i64)),
        "for_in_statement" => {
            let body = node.child_by_field_name("body");
            let start = body.map_or(node.start_byte(), |body| body.start_byte());
            (start as i64, -(node.end_byte() as i64))
        }
        _ => (node.end_byte() as i64, -(node.start_byte() as i64)),
    }
}

pub fn js_branch_info(node: Node<'_>, owner: Node<'_>) -> (ExpiryRange, SkipRanges) {
    let mut skips: Vec<(usize, usize)> = Vec::new();
    let in_closure = in_nested_closure(node, owner);
    for ancestor in ancestors(node) {
        if ancestor == owner || VAR_SCOPES.contains(&ancestor.kind()) {
            break;
        }
        let branch = js_branch_node(ancestor, node.start_byte());
        let (expiry, extra) = js_terminating_step(branch, owner, in_closure);
        skips.extend(extra);
        if expiry.is_some() {
            return (expiry, skips);
        }
        if let Some(window) = js_sibling_skip(ancestor, branch) {
            skips.push(window);
        }
    }
    (None, skips)
}
