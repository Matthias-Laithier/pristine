use super::super::super::branches::{
    PY_FN_KINDS, py_block_terminates, py_branch_info, py_branch_node, py_can_cap_branch, py_finally_has_jump,
    py_handler_block, py_try_body_clear_window, py_try_skips,
};
use super::super::types::{Bindings, ENV_NONE, EnvEvents, ExpiryRange, OuterState, SkipRanges};
use super::{py_if_branch_partition, py_try_handler_partition};
use crate::checks::boundaries::data_flow::scattered_settings::shared::{ancestors, branch_clears_or_terminates};
use crate::syntax::{ParsedFile, named_children};
use rustc_hash::FxHashSet;
use tree_sitter::Node;

pub struct PyBodyContext<'a, 'tree> {
    pub parsed: &'a ParsedFile,
    pub body: Node<'tree>,
    pub bindings: &'a Bindings,
    pub has_os: bool,
    pub events: EnvEvents<'tree>,
    pub declared: FxHashSet<String>,
    pub outer: OuterState,
    pub nonlocal_names: FxHashSet<String>,
}
impl PyBodyContext<'_, '_> {
    pub(crate) fn mark_local(&mut self, name: &str) {
        if !self.nonlocal_names.contains(name) {
            self.declared.insert(name.to_string());
        }
    }
}
pub(crate) fn record_py_env_level(ctx: &mut PyBodyContext<'_, '_>, node: Node<'_>, name: &str, level: i32) {
    let (expiry, skips) = py_branch_info(node, ctx.body);
    ctx.events
        .entry(name.to_string())
        .or_default()
        .push((node.end_byte(), expiry, skips, level));
}
fn entry_clears(events: &EnvEvents<'_>, name: &str, branch: Option<Node<'_>>) -> bool {
    branch_clears_or_terminates(
        events.get(name).map(Vec::as_slice).unwrap_or_default(),
        branch,
        ENV_NONE,
        py_block_terminates,
    )
}
fn exhaustive_if_parent<'tree>(
    ancestor: Node<'tree>,
    branch: Node<'tree>,
    events: &EnvEvents<'_>,
    name: &str,
) -> Option<(Node<'tree>, SkipRanges)> {
    let (if_stmt, prior, rest, skip_start) = py_if_branch_partition(ancestor, branch)?;
    let prior_clear = prior.into_iter().all(|branch| entry_clears(events, name, branch));
    (prior_clear && rest.into_iter().all(py_block_terminates)).then(|| {
        (
            if_stmt,
            skip_start.map_or_else(Vec::new, |start| vec![(start, if_stmt.end_byte())]),
        )
    })
}
fn try_of(ancestor: Node<'_>) -> Option<Node<'_>> {
    let try_stmt = (ancestor.kind() == "try_statement")
        .then_some(ancestor)
        .or_else(|| ancestor.parent())?;
    (try_stmt.kind() == "try_statement").then_some(try_stmt)
}
fn except_handlers(try_stmt: Node<'_>) -> Vec<Node<'_>> {
    named_children(try_stmt)
        .into_iter()
        .filter(|child| matches!(child.kind(), "except_clause" | "except_group_clause"))
        .collect()
}
fn handlers_terminate(try_stmt: Node<'_>) -> bool {
    except_handlers(try_stmt)
        .into_iter()
        .all(|handler| py_block_terminates(py_handler_block(handler)))
}
fn else_case<'tree>(try_stmt: Node<'tree>, events: &EnvEvents<'_>, name: &str) -> Option<(Node<'tree>, SkipRanges)> {
    let ok = except_handlers(try_stmt)
        .into_iter()
        .all(|handler| entry_clears(events, name, py_handler_block(handler)));
    ok.then(|| (try_stmt, py_try_skips(try_stmt, false)))
}
fn handler_case<'tree>(
    try_stmt: Node<'tree>,
    ancestor: Node<'tree>,
    events: &EnvEvents<'_>,
    name: &str,
) -> Option<(Node<'tree>, SkipRanges)> {
    let handlers = except_handlers(try_stmt);
    let (prior, rest, trailing) = py_try_handler_partition(try_stmt, ancestor, &handlers)?;
    let prior_clear = prior.into_iter().all(|branch| entry_clears(events, name, branch));
    (prior_clear && rest.into_iter().all(py_block_terminates)).then(|| {
        let mut skips = trailing;
        skips.extend(py_try_skips(try_stmt, false));
        (try_stmt, skips)
    })
}
fn exhaustive_try_parent<'tree>(
    ancestor: Node<'tree>,
    events: &EnvEvents<'_>,
    name: &str,
) -> Option<(Node<'tree>, SkipRanges)> {
    let try_stmt = try_of(ancestor)?;
    if py_finally_has_jump(try_stmt) {
        return None;
    }
    match ancestor.kind() {
        "try_statement" => handlers_terminate(try_stmt).then(|| (try_stmt, py_try_skips(try_stmt, true))),
        "else_clause" => else_case(try_stmt, events, name),
        _ => handler_case(try_stmt, ancestor, events, name),
    }
}
pub(crate) fn is_exhaustive_branch<'tree>(
    ancestor: Node<'tree>,
    branch: Node<'tree>,
    events: &EnvEvents<'_>,
    name: &str,
) -> Option<(Node<'tree>, SkipRanges)> {
    match ancestor.kind() {
        "if_statement" | "elif_clause" => exhaustive_if_parent(ancestor, branch, events, name),
        "else_clause" if ancestor.parent().is_some_and(|parent| parent.kind() == "if_statement") => {
            exhaustive_if_parent(ancestor, branch, events, name)
        }
        "try_statement" | "else_clause" | "except_clause" | "except_group_clause" => {
            exhaustive_try_parent(ancestor, events, name)
        }
        _ => None,
    }
}

fn scope_end(ancestor: Node<'_>, body: Node<'_>) -> bool {
    ancestor == body || PY_FN_KINDS.contains(&ancestor.kind())
}
fn exhaustive_step<'tree>(
    ctx: &PyBodyContext<'_, '_>,
    ancestor: Node<'tree>,
    branch: Node<'tree>,
    name: &str,
    skips: &mut SkipRanges,
) -> Option<Node<'tree>> {
    let (promoted, extra_skips) = is_exhaustive_branch(ancestor, branch, &ctx.events, name)?;
    skips.extend(extra_skips);
    Some(promoted)
}
fn cap_update(
    cap_range: &mut ExpiryRange,
    ctx: &PyBodyContext<'_, '_>,
    ancestor: Node<'_>,
    branch: Node<'_>,
    node: Node<'_>,
) {
    if py_can_cap_branch(ancestor, branch, node.start_byte(), ctx.body) {
        *cap_range = Some((branch.start_byte(), branch.end_byte()));
    }
}
fn try_window_step(ancestor: Node<'_>, current: Node<'_>, skips: &mut SkipRanges) -> Option<ExpiryRange> {
    let (window, extra) = py_try_body_clear_window(ancestor, current.start_byte())?;
    skips.extend(extra);
    Some(Some(window))
}
pub(crate) fn clear_window_and_cap(
    ctx: &PyBodyContext<'_, '_>,
    node: Node<'_>,
    name: &str,
) -> (ExpiryRange, SkipRanges, ExpiryRange) {
    let mut current = node;
    let mut cap_range: ExpiryRange = None;
    let mut skips: SkipRanges = Vec::new();
    for ancestor in ancestors(node) {
        if scope_end(ancestor, ctx.body) {
            return (None, skips, cap_range);
        }
        let Some(branch) = py_branch_node(ancestor, current.start_byte()) else {
            continue;
        };
        let branch_range = (branch.start_byte(), branch.end_byte());
        cap_update(&mut cap_range, ctx, ancestor, branch, node);
        if let Some(promoted) = exhaustive_step(ctx, ancestor, branch, name, &mut skips) {
            current = promoted;
            continue;
        }
        if ancestor.kind() == "try_statement"
            && let Some(window) = try_window_step(ancestor, current, &mut skips)
        {
            return (window, skips, cap_range);
        }
        return (Some(branch_range), skips, cap_range);
    }
    (None, skips, cap_range)
}
