mod python_termination;
mod python_windows;
mod script;
use super::shared::{ExpiryRange, SkipRanges, ancestors};
use crate::syntax::named_children;
pub use python_termination::{py_block_terminates, py_finally_has_jump, py_handler_block};
pub use python_windows::{py_branch_info, py_branch_node, py_can_cap_branch, py_try_body_clear_window, py_try_skips};
pub use script::{
    js_body_terminates, js_branch_info, js_branch_node, js_can_cap_branch, js_closure_can_cap, js_finally_has_jump,
    js_try_skips, script_event_order,
};
use tree_sitter::Node;

pub const EARLY_EXIT_KINDS: &[&str] = &["break_statement", "continue_statement"];
pub const PY_FN_KINDS: &[&str] = &["function_definition", "lambda"];
pub const PY_SCOPE_KINDS: &[&str] = &["function_definition", "lambda", "module"];
pub const PY_LOOP_KINDS: &[&str] = &["for_statement", "while_statement"];
pub const PY_JUMP_STOPS: &[&str] = &[
    "function_definition",
    "lambda",
    "class_definition",
    "for_statement",
    "while_statement",
];
pub const PY_WHOLE_BRANCHES: &[&str] = &[
    "for_statement",
    "while_statement",
    "else_clause",
    "except_clause",
    "except_group_clause",
    "case_clause",
];
pub const PY_TERMINATING: &[&str] = &["return_statement", "raise_statement"];
pub const PY_EXCEPT_KINDS: &[&str] = &["except_clause", "except_group_clause"];
pub(super) const PY_TERNARY_PARTS: usize = 3;
pub(super) const SCRIPT_COMMENT_KINDS: &[&str] = &["comment", "line_comment", "block_comment"];
pub const JS_LOOP_KINDS: &[&str] = &["while_statement", "do_statement", "for_statement", "for_in_statement"];
pub const JS_BODY_BRANCHES: &[&str] = &[
    "while_statement",
    "do_statement",
    "for_statement",
    "for_in_statement",
    "catch_clause",
];
pub const JS_BREAK_STOPS: &[&str] = &[
    "function_definition",
    "function_declaration",
    "generator_function_declaration",
    "method_definition",
    "lambda",
    "arrow_function",
    "function_expression",
    "program",
    "while_statement",
    "do_statement",
    "for_statement",
    "for_in_statement",
    "switch_statement",
];
pub const JS_SWITCH_ARMS: &[&str] = &["switch_case", "switch_default"];
pub const JS_TERMINATING: &[&str] = &["return_statement", "throw_statement"];
pub(super) const BREAK_KIND: &[&str] = &["break_statement"];
pub(super) const CONTINUE_KIND: &[&str] = &["continue_statement"];
pub(super) const JS_SHORT_CIRCUIT_OPS: &[&str] = &["&&", "||", "??"];
pub fn js_loop_stops() -> &'static [&'static str] {
    &JS_BREAK_STOPS[..12]
}
pub(super) fn find_clause<'tree>(container: Node<'tree>, kind: &str) -> Option<Node<'tree>> {
    named_children(container).into_iter().find(|child| child.kind() == kind)
}
pub fn enclosing_try_clause_end(
    node: Node<'_>,
    owner: Node<'_>,
    scope_stops: &[&str],
    finally_kind: &str,
) -> Option<usize> {
    for ancestor in ancestors(node) {
        if ancestor == owner || scope_stops.contains(&ancestor.kind()) {
            return None;
        }
        if ancestor.kind() != "try_statement" {
            continue;
        }
        if let Some(body) = ancestor.child_by_field_name("body")
            && body.start_byte() <= node.start_byte()
            && node.start_byte() <= body.end_byte()
        {
            return Some(body.end_byte());
        }
        if let Some(finally) = find_clause(ancestor, finally_kind)
            && node.start_byte() < finally.start_byte()
        {
            return Some(finally.start_byte());
        }
    }
    None
}
pub fn has_prior_jump(branch: Node<'_>, clear_byte: usize, stops: &[&str], kinds: &[&str]) -> bool {
    crate::syntax::parsing::owned_nodes(branch, stops)
        .into_iter()
        .any(|node| kinds.contains(&node.kind()) && node.start_byte() < clear_byte)
}
fn try_post_clause_step(
    try_stmt: Node<'_>,
    branch_start: usize,
    handlers_terminate: fn(Node<'_>) -> bool,
) -> (Option<usize>, bool, Option<(usize, usize)>) {
    if let Some(body) = try_stmt.child_by_field_name("body")
        && body.start_byte() <= branch_start
        && branch_start <= body.end_byte()
    {
        let else_skip = find_clause(try_stmt, "else_clause").map(|clause| (clause.start_byte(), clause.end_byte()));
        return (Some(body.end_byte()), handlers_terminate(try_stmt), else_skip);
    }
    if let Some(finally) = find_clause(try_stmt, "finally_clause")
        && branch_start < finally.start_byte()
    {
        return (Some(finally.start_byte()), true, None);
    }
    (None, true, None)
}
fn record_try_skip(
    ancestor: Node<'_>,
    branch_start: usize,
    skip_from: usize,
    handlers_terminate: fn(Node<'_>) -> bool,
    skips: &mut Vec<(usize, usize)>,
) -> Option<(usize, bool)> {
    let (clause_end, bounded, else_skip) = try_post_clause_step(ancestor, branch_start, handlers_terminate);
    let clause_end = clause_end?;
    if skip_from < clause_end {
        skips.push((skip_from, clause_end));
    }
    if let Some(else_skip) = else_skip {
        skips.push(else_skip);
    }
    Some((ancestor.end_byte(), bounded))
}
pub fn terminating_expiry_and_skips(
    branch: Node<'_>,
    owner: Node<'_>,
    scope_stops: &[&str],
    handlers_terminate: fn(Node<'_>) -> bool,
    finally_has_jump: fn(Node<'_>) -> bool,
) -> (ExpiryRange, SkipRanges) {
    let mut skips: Vec<(usize, usize)> = Vec::new();
    let mut outer_end = branch.end_byte();
    let mut unbounded = false;
    for ancestor in
        ancestors(branch).take_while(|ancestor| *ancestor != owner && !scope_stops.contains(&ancestor.kind()))
    {
        if ancestor.kind() != "try_statement" {
            continue;
        }
        let Some((next_skip, bounded)) =
            record_try_skip(ancestor, branch.start_byte(), outer_end, handlers_terminate, &mut skips)
        else {
            continue;
        };
        outer_end = next_skip;
        if !bounded || finally_has_jump(ancestor) {
            unbounded = true;
            break;
        }
    }
    let expiry = (!unbounded).then_some((branch.start_byte(), outer_end));
    (expiry, skips)
}
