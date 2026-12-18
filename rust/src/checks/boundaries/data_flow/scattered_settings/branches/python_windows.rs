use super::python_termination::{py_block_terminates, py_finally_has_jump, py_try_handlers_terminate};
use super::{
    ExpiryRange, PY_EXCEPT_KINDS, PY_JUMP_STOPS, PY_SCOPE_KINDS, PY_TERNARY_PARTS, PY_WHOLE_BRANCHES, SkipRanges,
    ancestors, enclosing_try_clause_end, has_prior_jump, terminating_expiry_and_skips,
};
use crate::syntax::named_children;
use tree_sitter::Node;

fn branch_target(ancestor: Node<'_>) -> Option<Node<'_>> {
    ancestor
        .child_by_field_name("body")
        .or_else(|| ancestor.child_by_field_name("consequence"))
        .or_else(|| {
            named_children(ancestor)
                .into_iter()
                .find(|child| child.kind() == "block")
        })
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
    match ancestor.kind() {
        kind if PY_WHOLE_BRANCHES.contains(&kind) => {
            let target = branch_target(ancestor)?;
            (target.start_byte() <= byte && byte <= target.end_byte()).then_some(target)
        }
        "boolean_operator" | "conditional_expression" => py_expr_branch(ancestor, byte),
        "if_statement" | "elif_clause" | "try_statement" => {
            let field = if ancestor.kind() == "try_statement" {
                "body"
            } else {
                "consequence"
            };
            ancestor
                .child_by_field_name(field)
                .filter(|body| body.start_byte() <= byte && byte <= body.end_byte())
        }
        _ => None,
    }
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
fn py_if_window(ancestor: Node<'_>, byte: usize) -> Option<(usize, usize)> {
    let body = ancestor.child_by_field_name("consequence")?;
    (body.start_byte() <= byte && byte <= body.end_byte() && body.end_byte() < ancestor.end_byte())
        .then(|| (body.end_byte(), ancestor.end_byte()))
}
fn py_elif_window(ancestor: Node<'_>) -> Option<(usize, usize)> {
    let parent = ancestor.parent()?;
    (ancestor.end_byte() < parent.end_byte()).then(|| (ancestor.end_byte(), parent.end_byte()))
}
fn py_ternary_window(ancestor: Node<'_>, byte: usize) -> Option<(usize, usize)> {
    let parts: Vec<Node<'_>> = named_children(ancestor)
        .into_iter()
        .filter(|child| child.kind() != "comment")
        .collect();
    if parts.len() < PY_TERNARY_PARTS {
        return None;
    }
    let first = parts[0];
    (first.start_byte() <= byte && byte <= first.end_byte() && first.end_byte() < ancestor.end_byte())
        .then(|| (first.end_byte(), ancestor.end_byte()))
}
fn py_case_window(ancestor: Node<'_>) -> Option<(usize, usize)> {
    let match_stmt = ancestor.parent()?.parent()?;
    (ancestor.end_byte() < match_stmt.end_byte()).then(|| (ancestor.end_byte(), match_stmt.end_byte()))
}
fn py_sibling_skip_window(ancestor: Node<'_>, byte: usize) -> Option<(usize, usize)> {
    match ancestor.kind() {
        "if_statement" => py_if_window(ancestor, byte),
        "elif_clause" => py_elif_window(ancestor),
        kind if PY_EXCEPT_KINDS.contains(&kind) => py_try_sibling_skip(ancestor),
        "conditional_expression" => py_ternary_window(ancestor, byte),
        "case_clause" => py_case_window(ancestor),
        _ => None,
    }
}
fn py_terminating_step(branch: Option<Node<'_>>, scope_body: Node<'_>) -> (ExpiryRange, SkipRanges) {
    let Some(branch) = branch.filter(|branch| py_block_terminates(Some(*branch))) else {
        return (None, Vec::new());
    };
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
        && !has_prior_jump(branch, clear_byte, PY_JUMP_STOPS, super::EARLY_EXIT_KINDS)
}
pub fn py_try_body_clear_window(ancestor: Node<'_>, byte: usize) -> Option<((usize, usize), SkipRanges)> {
    let body = ancestor.child_by_field_name("body")?;
    if !(body.start_byte() <= byte && byte <= body.end_byte()) {
        return None;
    }
    let else_clause = named_children(ancestor)
        .into_iter()
        .find(|child| child.kind() == "else_clause");
    if let Some(else_clause) = else_clause
        && body.end_byte() < else_clause.start_byte()
    {
        return Some((
            (body.start_byte(), else_clause.end_byte()),
            vec![(body.end_byte(), else_clause.start_byte())],
        ));
    }
    Some(((body.start_byte(), body.end_byte()), Vec::new()))
}
