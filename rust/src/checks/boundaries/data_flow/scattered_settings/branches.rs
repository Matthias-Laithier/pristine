//! SAFE-1 control-flow branch analysis for Python and script timelines.

use tree_sitter::Node;

use super::timeline::{ExpiryRange, SkipRanges};
use crate::clients::script_calls::VAR_SCOPES;
use crate::syntax::parsing::owned_nodes;
use crate::syntax::python_scopes::ancestors;
use crate::syntax::{FUNCTION_KINDS, named_children};

pub const EARLY_EXIT_KINDS: &[&str] = &["break_statement", "continue_statement"];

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
        let body = ancestor.child_by_field_name("body");
        if body.is_some_and(|body| body.start_byte() <= node.start_byte() && node.start_byte() <= body.end_byte()) {
            return body.map(|body| body.end_byte());
        }
        let finally = named_children(ancestor)
            .into_iter()
            .find(|child| child.kind() == finally_kind);
        if finally.is_some_and(|finally| node.start_byte() < finally.start_byte()) {
            return finally.map(|finally| finally.start_byte());
        }
    }
    None
}

pub fn has_prior_jump(branch: Node<'_>, clear_byte: usize, stops: &[&str], kinds: &[&str]) -> bool {
    owned_nodes(branch, stops)
        .into_iter()
        .any(|node| kinds.contains(&node.kind()) && node.start_byte() < clear_byte)
}

fn try_post_clause_step(
    try_stmt: Node<'_>,
    branch_start: usize,
    handlers_terminate: fn(Node<'_>) -> bool,
) -> (Option<usize>, bool, Option<(usize, usize)>) {
    let body = try_stmt.child_by_field_name("body");
    if body.is_some_and(|body| body.start_byte() <= branch_start && branch_start <= body.end_byte()) {
        let else_clause = named_children(try_stmt)
            .into_iter()
            .find(|child| child.kind() == "else_clause");
        let else_skip = else_clause.map(|clause| (clause.start_byte(), clause.end_byte()));
        return (
            body.map(|body| body.end_byte()),
            handlers_terminate(try_stmt),
            else_skip,
        );
    }
    let finally = named_children(try_stmt)
        .into_iter()
        .find(|child| child.kind() == "finally_clause");
    if finally.is_some_and(|finally| branch_start < finally.start_byte()) {
        return (finally.map(|finally| finally.start_byte()), true, None);
    }
    (None, true, None)
}

pub fn terminating_expiry_and_skips(
    branch: Node<'_>,
    owner: Node<'_>,
    scope_stops: &[&str],
    handlers_terminate: fn(Node<'_>) -> bool,
    finally_has_jump: fn(Node<'_>) -> bool,
) -> (ExpiryRange, SkipRanges) {
    let mut skips: Vec<(usize, usize)> = Vec::new();
    let mut skip_from = branch.end_byte();
    let mut outer_end = branch.end_byte();
    let mut unbounded = false;
    for ancestor in ancestors(branch) {
        if ancestor == owner || scope_stops.contains(&ancestor.kind()) {
            break;
        }
        if ancestor.kind() != "try_statement" {
            continue;
        }
        let (clause_end, bounded, else_skip) = try_post_clause_step(ancestor, branch.start_byte(), handlers_terminate);
        let Some(clause_end) = clause_end else {
            continue;
        };
        if skip_from < clause_end {
            skips.push((skip_from, clause_end));
        }
        if let Some(else_skip) = else_skip {
            skips.push(else_skip);
        }
        skip_from = ancestor.end_byte();
        outer_end = ancestor.end_byte();
        if !bounded || finally_has_jump(ancestor) {
            unbounded = true;
            break;
        }
    }
    (
        if unbounded {
            None
        } else {
            Some((branch.start_byte(), outer_end))
        },
        skips,
    )
}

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
const PY_TERNARY_PARTS: usize = 3;

fn py_if_terminates(if_stmt: Node<'_>) -> bool {
    let else_clause = named_children(if_stmt)
        .into_iter()
        .find(|child| child.kind() == "else_clause");
    let Some(else_clause) = else_clause else {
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
    let finally = named_children(try_stmt)
        .into_iter()
        .find(|child| child.kind() == "finally_clause");
    if let Some(finally) = finally {
        if py_block_terminates(py_handler_block(finally)) {
            return true;
        }
        if owned_nodes(finally, PY_JUMP_STOPS)
            .into_iter()
            .any(|node| EARLY_EXIT_KINDS.contains(&node.kind()))
        {
            return false;
        }
    }
    let else_clause = named_children(try_stmt)
        .into_iter()
        .find(|child| child.kind() == "else_clause");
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
    if owned_nodes(block, PY_JUMP_STOPS)
        .into_iter()
        .any(|node| EARLY_EXIT_KINDS.contains(&node.kind()))
    {
        return false;
    }
    let last = named_children(block)
        .into_iter()
        .filter(|child| child.kind() != "comment")
        .next_back();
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

fn py_expr_branch(ancestor: Node<'_>, byte: usize) -> Option<Node<'_>> {
    if ancestor.kind() == "boolean_operator" {
        let right = ancestor.child_by_field_name("right");
        return right.filter(|right| right.start_byte() <= byte && byte <= right.end_byte());
    }
    let parts: Vec<Node<'_>> = named_children(ancestor)
        .into_iter()
        .filter(|child| child.kind() != "comment")
        .collect();
    if ancestor.kind() != "conditional_expression" || parts.len() < PY_TERNARY_PARTS {
        return None;
    }
    [parts[0], parts[2]]
        .into_iter()
        .find(|arm| arm.start_byte() <= byte && byte <= arm.end_byte())
}

pub fn py_branch_node(ancestor: Node<'_>, byte: usize) -> Option<Node<'_>> {
    if PY_WHOLE_BRANCHES.contains(&ancestor.kind()) {
        let body = ancestor
            .child_by_field_name("body")
            .or_else(|| ancestor.child_by_field_name("consequence"));
        let target = body.or_else(|| {
            named_children(ancestor)
                .into_iter()
                .find(|child| child.kind() == "block")
        })?;
        return (target.start_byte() <= byte && byte <= target.end_byte()).then_some(target);
    }
    if matches!(ancestor.kind(), "boolean_operator" | "conditional_expression") {
        return py_expr_branch(ancestor, byte);
    }
    if !matches!(ancestor.kind(), "if_statement" | "elif_clause" | "try_statement") {
        return None;
    }
    let body = ancestor.child_by_field_name(if ancestor.kind() == "try_statement" {
        "body"
    } else {
        "consequence"
    });
    body.filter(|body| body.start_byte() <= byte && byte <= body.end_byte())
}

pub fn py_handler_block(clause: Node<'_>) -> Option<Node<'_>> {
    named_children(clause).into_iter().find(|child| child.kind() == "block")
}

pub fn py_try_skips(try_stmt: Node<'_>, include_except: bool) -> SkipRanges {
    named_children(try_stmt)
        .into_iter()
        .filter(|child| {
            if include_except {
                PY_EXCEPT_KINDS.contains(&child.kind()) || child.kind() == "finally_clause"
            } else {
                child.kind() == "finally_clause"
            }
        })
        .map(|child| (child.start_byte(), child.end_byte()))
        .collect()
}

pub fn py_can_cap_branch(ancestor: Node<'_>, branch: Node<'_>, clear_byte: usize, scope_body: Node<'_>) -> bool {
    ancestor.kind() != "try_statement"
        && enclosing_try_clause_end(branch, scope_body, PY_SCOPE_KINDS, "finally_clause").is_none()
        && !has_prior_jump(branch, clear_byte, PY_JUMP_STOPS, EARLY_EXIT_KINDS)
}

pub fn py_try_body_clear_window(ancestor: Node<'_>, byte: usize) -> Option<((usize, usize), SkipRanges)> {
    let body = ancestor.child_by_field_name("body")?;
    if !(body.start_byte() <= byte && byte <= body.end_byte()) {
        return None;
    }
    let else_clause = named_children(ancestor)
        .into_iter()
        .find(|child| child.kind() == "else_clause");
    if let Some(else_clause) = else_clause {
        if body.end_byte() < else_clause.start_byte() {
            return Some((
                (body.start_byte(), else_clause.end_byte()),
                vec![(body.end_byte(), else_clause.start_byte())],
            ));
        }
    }
    Some(((body.start_byte(), body.end_byte()), Vec::new()))
}

fn py_try_sibling_skip(ancestor: Node<'_>) -> Option<(usize, usize)> {
    let parent = ancestor.parent()?;
    if ancestor.kind() == "except_clause" {
        let finally = named_children(parent)
            .into_iter()
            .find(|child| child.kind() == "finally_clause");
        let high = finally.map_or(parent.end_byte(), |finally| finally.start_byte());
        return (ancestor.end_byte() < high).then(|| (ancestor.end_byte(), high));
    }
    named_children(parent)
        .into_iter()
        .find(|child| child.kind() == "else_clause")
        .map(|clause| (clause.start_byte(), clause.end_byte()))
}

fn py_sibling_skip_window(ancestor: Node<'_>, byte: usize) -> Option<(usize, usize)> {
    if ancestor.kind() == "if_statement" {
        let body = ancestor.child_by_field_name("consequence");
        if body.is_some_and(|body| {
            body.start_byte() <= byte && byte <= body.end_byte() && body.end_byte() < ancestor.end_byte()
        }) {
            let body = body.expect("body");
            return Some((body.end_byte(), ancestor.end_byte()));
        }
    }
    if ancestor.kind() == "elif_clause" {
        if let Some(parent) = ancestor.parent() {
            if ancestor.end_byte() < parent.end_byte() {
                return Some((ancestor.end_byte(), parent.end_byte()));
            }
        }
    }
    if PY_EXCEPT_KINDS.contains(&ancestor.kind()) {
        return py_try_sibling_skip(ancestor);
    }
    if ancestor.kind() == "conditional_expression" {
        let parts: Vec<Node<'_>> = named_children(ancestor)
            .into_iter()
            .filter(|child| child.kind() != "comment")
            .collect();
        if parts.len() >= PY_TERNARY_PARTS
            && parts[0].start_byte() <= byte
            && byte <= parts[0].end_byte()
            && parts[0].end_byte() < ancestor.end_byte()
        {
            return Some((parts[0].end_byte(), ancestor.end_byte()));
        }
    }
    if ancestor.kind() == "case_clause" {
        if let Some(parent) = ancestor.parent() {
            if let Some(match_stmt) = parent.parent() {
                if ancestor.end_byte() < match_stmt.end_byte() {
                    return Some((ancestor.end_byte(), match_stmt.end_byte()));
                }
            }
        }
    }
    None
}

fn py_try_handlers_terminate(try_stmt: Node<'_>) -> bool {
    named_children(try_stmt)
        .into_iter()
        .filter(|child| PY_EXCEPT_KINDS.contains(&child.kind()))
        .all(|handler| py_block_terminates(py_handler_block(handler)))
}

pub fn py_finally_has_jump(try_stmt: Node<'_>) -> bool {
    named_children(try_stmt)
        .into_iter()
        .find(|child| child.kind() == "finally_clause")
        .is_some_and(|finally| {
            owned_nodes(finally, PY_JUMP_STOPS)
                .into_iter()
                .any(|node| EARLY_EXIT_KINDS.contains(&node.kind()))
        })
}

fn py_terminating_step(branch: Option<Node<'_>>, scope_body: Node<'_>) -> (ExpiryRange, SkipRanges) {
    let Some(branch) = branch else {
        return (None, Vec::new());
    };
    if !py_block_terminates(Some(branch)) {
        return (None, Vec::new());
    }
    terminating_expiry_and_skips(
        branch,
        scope_body,
        PY_SCOPE_KINDS,
        py_try_handlers_terminate,
        py_finally_has_jump,
    )
}

pub fn py_branch_info(node: Node<'_>, scope_body: Node<'_>) -> (ExpiryRange, SkipRanges) {
    let mut skips: Vec<(usize, usize)> = Vec::new();
    for ancestor in ancestors(node) {
        if ancestor == scope_body || PY_SCOPE_KINDS.contains(&ancestor.kind()) {
            break;
        }
        let branch = py_branch_node(ancestor, node.start_byte());
        let (expiry, extra) = py_terminating_step(branch, scope_body);
        skips.extend(extra);
        if expiry.is_some() {
            return (expiry, skips);
        }
        if let Some(window) = py_sibling_skip_window(ancestor, node.start_byte()) {
            skips.push(window);
        }
    }
    (None, skips)
}

const SCRIPT_COMMENT_KINDS: &[&str] = &["comment", "line_comment", "block_comment"];
pub const JS_LOOP_KINDS: &[&str] = &["while_statement", "do_statement", "for_statement", "for_in_statement"];
pub const JS_BODY_BRANCHES: &[&str] = &[
    "while_statement",
    "do_statement",
    "for_statement",
    "for_in_statement",
    "catch_clause",
];
pub const JS_LOOP_STOPS: &[&str] = &[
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
const BREAK_KIND: &[&str] = &["break_statement"];
const CONTINUE_KIND: &[&str] = &["continue_statement"];
const JS_SHORT_CIRCUIT_OPS: &[&str] = &["&&", "||", "??"];

fn js_first_non_comment(node: Node<'_>) -> Option<Node<'_>> {
    named_children(node)
        .into_iter()
        .find(|child| !SCRIPT_COMMENT_KINDS.contains(&child.kind()))
}

fn js_last_non_comment(node: Node<'_>) -> Option<Node<'_>> {
    named_children(node)
        .into_iter()
        .rev()
        .find(|child| !SCRIPT_COMMENT_KINDS.contains(&child.kind()))
}

fn has_jump(node: Node<'_>, before_byte: Option<usize>, stops: &[&str], kinds: &[&str]) -> bool {
    owned_nodes(node, stops)
        .into_iter()
        .any(|jump| kinds.contains(&jump.kind()) && before_byte.is_none_or(|before| jump.start_byte() < before))
}

fn js_has_uncaptured_jump(node: Node<'_>, before_byte: Option<usize>, ignore_break: bool) -> bool {
    if !ignore_break && has_jump(node, before_byte, JS_BREAK_STOPS, BREAK_KIND) {
        return true;
    }
    has_jump(node, before_byte, JS_LOOP_STOPS, CONTINUE_KIND)
}

fn in_nested_closure(node: Node<'_>, owner: Node<'_>) -> bool {
    for ancestor in ancestors(node) {
        if ancestor == owner {
            return false;
        }
        if VAR_SCOPES.contains(&ancestor.kind()) {
            return true;
        }
    }
    false
}

fn js_try_exits(try_stmt: Node<'_>, allow_break: bool) -> bool {
    if let Some(finally) = try_stmt.child_by_field_name("finalizer") {
        if js_exits(
            finally
                .child_by_field_name("body")
                .or_else(|| js_first_non_comment(finally)),
            allow_break,
        ) {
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

fn js_exits(body: Option<Node<'_>>, allow_break: bool) -> bool {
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

fn js_expr_branch(ancestor: Node<'_>, byte: usize) -> Option<Node<'_>> {
    if ancestor.kind() == "binary_expression" {
        let operator = ancestor.child_by_field_name("operator");
        let right = ancestor.child_by_field_name("right");
        let in_right = right.is_some_and(|right| right.start_byte() <= byte && byte <= right.end_byte());
        return right
            .filter(|_| operator.is_some_and(|operator| JS_SHORT_CIRCUIT_OPS.contains(&operator.kind())) && in_right);
    }
    ["consequence", "alternative"].into_iter().find_map(|field| {
        ancestor
            .child_by_field_name(field)
            .filter(|arm| arm.start_byte() <= byte && byte <= arm.end_byte())
    })
}

pub fn js_branch_node(ancestor: Node<'_>, byte: usize) -> Option<Node<'_>> {
    if ancestor.kind() == "else_clause" {
        return Some(js_first_non_comment(ancestor).unwrap_or(ancestor));
    }
    if JS_SWITCH_ARMS.contains(&ancestor.kind()) {
        return Some(ancestor);
    }
    if matches!(ancestor.kind(), "binary_expression" | "ternary_expression") {
        return js_expr_branch(ancestor, byte);
    }
    if JS_BODY_BRANCHES.contains(&ancestor.kind()) || matches!(ancestor.kind(), "if_statement" | "try_statement") {
        let field = if ancestor.kind() == "if_statement" {
            "consequence"
        } else {
            "body"
        };
        if let Some(body) = ancestor.child_by_field_name(field) {
            if body.start_byte() <= byte && byte <= body.end_byte() {
                return Some(body);
            }
        }
        let increment = if ancestor.kind() == "for_statement" {
            ancestor.child_by_field_name("increment")
        } else {
            None
        };
        return increment.filter(|increment| increment.start_byte() <= byte && byte <= increment.end_byte());
    }
    None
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
    if matches!(ancestor.kind(), "if_statement" | "ternary_expression") {
        if let Some(branch) = branch {
            if ancestor.child_by_field_name("consequence") == Some(branch) && branch.end_byte() < ancestor.end_byte() {
                return Some((branch.end_byte(), ancestor.end_byte()));
            }
        }
    }
    if JS_SWITCH_ARMS.contains(&ancestor.kind()) {
        if let Some(parent) = ancestor.parent() {
            if ancestor.end_byte() < parent.end_byte() && js_exits(Some(ancestor), true) {
                return Some((ancestor.end_byte(), parent.end_byte()));
            }
        }
    }
    None
}

fn js_try_handlers_terminate(try_stmt: Node<'_>) -> bool {
    try_stmt
        .child_by_field_name("handler")
        .is_none_or(|handler| js_body_terminates(handler.child_by_field_name("body")))
}

pub fn js_finally_has_jump(try_stmt: Node<'_>) -> bool {
    try_stmt
        .child_by_field_name("finalizer")
        .is_some_and(|finally| js_has_uncaptured_jump(finally, None, false))
}

fn js_terminating_step(branch: Option<Node<'_>>, owner: Node<'_>, in_closure: bool) -> (ExpiryRange, SkipRanges) {
    if in_closure || branch.is_none() || !js_body_terminates(branch) {
        return (None, Vec::new());
    }
    terminating_expiry_and_skips(
        branch.expect("branch"),
        owner,
        VAR_SCOPES,
        js_try_handlers_terminate,
        js_finally_has_jump,
    )
}

pub fn script_event_order(node: Node<'_>) -> (i64, i64) {
    if FUNCTION_KINDS.contains(&node.kind()) {
        return (node.start_byte() as i64, -(node.end_byte() as i64));
    }
    if node.kind() == "for_in_statement" {
        let body = node.child_by_field_name("body");
        let start = body.map_or(node.start_byte(), |body| body.start_byte());
        return (start as i64, -(node.end_byte() as i64));
    }
    (node.end_byte() as i64, -(node.start_byte() as i64))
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
