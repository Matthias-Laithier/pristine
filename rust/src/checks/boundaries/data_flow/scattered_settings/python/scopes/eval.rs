use super::super::flow_forwarding::split_local_import_targets;
use super::super::flow_sources::is_env_source_expr;
use super::super::syntax::{block_shadowed_names, bound_identifiers, with_bound_names};
use super::super::types::{ENV_INFERRED, ENV_NONE, ENV_PROVEN};
use super::context::{PyBodyContext, clear_window_and_cap, record_py_env_level};
use crate::checks::boundaries::data_flow::scattered_settings::shared::{cap_branch_entries, latest_entry_before};
use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

fn split_levels(local_raw: &FxHashMap<String, i32>) -> (FxHashMap<String, i32>, FxHashSet<String>) {
    let local_levels: FxHashMap<String, i32> = local_raw
        .iter()
        .filter(|(_, level)| **level > ENV_NONE)
        .map(|(variable, level)| (variable.clone(), *level))
        .collect();
    let cleared: FxHashSet<String> = local_raw
        .iter()
        .filter(|(_, level)| **level == ENV_NONE)
        .map(|(variable, _)| variable.clone())
        .collect();
    (local_levels, cleared)
}
fn merged_levels(
    outer: &FxHashMap<String, i32>,
    local: &FxHashMap<String, i32>,
    cleared: &FxHashSet<String>,
    blocked: &FxHashSet<String>,
) -> FxHashMap<String, i32> {
    let mut merged: FxHashMap<String, i32> = outer
        .iter()
        .filter(|(variable, _)| !cleared.contains(*variable))
        .map(|(variable, level)| (variable.clone(), *level))
        .collect();
    merged.extend(local.clone());
    merged.retain(|variable, _| !blocked.contains(variable));
    merged
}
pub(crate) fn eval_rhs_in_scope(ctx: &PyBodyContext<'_, '_>, node: Node<'_>, right: Node<'_>) -> i32 {
    let (outer_levels, outer_shadowed) = (&ctx.outer.0, &ctx.outer.1);
    let blocked = block_shadowed_names(ctx.parsed, node, true);
    let local_raw: FxHashMap<String, i32> = ctx
        .events
        .iter()
        .map(|(variable, entries)| (variable.clone(), latest_entry_before(entries, right.end_byte(), -1)))
        .collect();
    let (local_levels, mut cleared) = split_levels(&local_raw);
    cleared.extend(ctx.declared.iter().cloned());
    let levels = merged_levels(outer_levels, &local_levels, &cleared, &blocked);
    let mut shadowed = outer_shadowed.clone();
    shadowed.extend(blocked);
    shadowed.extend(cleared);
    let proven: FxHashSet<String> = levels
        .iter()
        .filter(|(_, level)| **level == ENV_PROVEN)
        .map(|(variable, _)| variable.clone())
        .collect();
    if is_env_source_expr(ctx.parsed, Some(right), ctx.bindings, &proven, ctx.has_os, &shadowed) {
        return ENV_PROVEN;
    }
    let active: FxHashSet<String> = levels.keys().cloned().collect();
    if is_env_source_expr(ctx.parsed, Some(right), ctx.bindings, &active, ctx.has_os, &shadowed) {
        ENV_INFERRED
    } else {
        ENV_NONE
    }
}
pub(crate) fn record_py_clears(
    ctx: &mut PyBodyContext<'_, '_>,
    node: Node<'_>,
    names: &FxHashSet<String>,
    start_byte: usize,
    mark_declared: bool,
) {
    for bound in names.iter().filter(|name| !name.is_empty()) {
        if mark_declared {
            ctx.mark_local(bound);
        }
        let (expiry, skips, cap_range) = clear_window_and_cap(ctx, node, bound);
        let mut entries = ctx.events.remove(bound).unwrap_or_default();
        if let Some(range) = cap_range {
            entries = cap_branch_entries(&entries, Some(range), start_byte);
        }
        entries.push((start_byte, expiry, skips, ENV_NONE));
        ctx.events.insert(bound.clone(), entries);
    }
}

fn body_range(body: Option<Node<'_>>) -> Option<(usize, usize)> {
    body.map(|body| (body.start_byte(), body.end_byte()))
}
fn proven_before(ctx: &PyBodyContext<'_, '_>, bound: &str, byte: usize) -> bool {
    if let Some(entries) = ctx.events.get(bound) {
        return latest_entry_before(entries, byte, ENV_NONE) == ENV_PROVEN;
    }
    !ctx.declared.contains(bound) && ctx.outer.0.get(bound).copied().unwrap_or_default() == ENV_PROVEN
}
fn record_for_header_clears(ctx: &mut PyBodyContext<'_, '_>, node: Node<'_>) {
    let left = node.child_by_field_name("left");
    let body = node.child_by_field_name("body");
    let start = body.map_or(node.start_byte(), |body| body.start_byte());
    for bound in bound_identifiers(ctx.parsed, left) {
        let is_proven = proven_before(ctx, &bound, node.start_byte());
        if body.is_some() && is_proven {
            ctx.mark_local(&bound);
            ctx.events
                .entry(bound)
                .or_default()
                .push((start, body_range(body), Vec::new(), ENV_NONE));
        } else {
            record_py_clears(ctx, node, &[bound].into_iter().collect(), start, true);
        }
    }
}
fn record_with_statement(ctx: &mut PyBodyContext<'_, '_>, node: Node<'_>) {
    let inner = node.child_by_field_name("body");
    let names = with_bound_names(ctx.parsed, node);
    record_py_clears(
        ctx,
        node,
        &names,
        inner.map_or(node.start_byte(), |inner| inner.start_byte()),
        true,
    );
}
fn record_import(ctx: &mut PyBodyContext<'_, '_>, node: Node<'_>) {
    let (cleared, proven) = split_local_import_targets(ctx.parsed, node);
    record_py_clears(ctx, node, &cleared, node.end_byte(), false);
    for name in proven {
        record_py_env_level(ctx, node, &name, ENV_PROVEN);
    }
}
pub(super) fn record_non_assignment(ctx: &mut PyBodyContext<'_, '_>, node: Node<'_>) {
    if node.kind() == "for_statement" {
        record_for_header_clears(ctx, node);
        return;
    }
    if node.kind() == "with_statement" {
        record_with_statement(ctx, node);
        return;
    }
    if matches!(node.kind(), "import_statement" | "import_from_statement") && ctx.body.kind() != "module" {
        record_import(ctx, node);
        return;
    }
    if matches!(node.kind(), "function_definition" | "class_definition")
        && let Some(name) = ctx.parsed.text_of(node.child_by_field_name("name"))
    {
        let name = name.to_string();
        record_py_clears(ctx, node, &[name].into_iter().collect(), node.start_byte(), true);
    }
}
