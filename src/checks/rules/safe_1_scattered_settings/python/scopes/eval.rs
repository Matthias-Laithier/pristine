use super::super::flow_sources::is_env_source_expr;
use super::super::syntax::block_shadowed_names;
use super::super::types::{ENV_INFERRED, ENV_NONE, ENV_PROVEN};
use super::context::PyBodyContext;
use crate::checks::boundaries::data_flow::common::unwrap_parens;
use crate::checks::rules::safe_1_scattered_settings::shared::latest_entry_before;
use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

fn has_active_env_event(ctx: &PyBodyContext<'_, '_>) -> bool {
    ctx.has_os
        || !ctx.outer.0.is_empty()
        || ctx
            .events
            .values()
            .any(|entries| entries.iter().any(|(_, _, _, level)| *level > ENV_NONE))
}

fn may_be_rhs_env_source(ctx: &PyBodyContext<'_, '_>, right: Node<'_>) -> bool {
    let Some(inner) = unwrap_parens(Some(right)) else {
        return false;
    };
    match ctx.parsed.kind_of(inner) {
        "identifier" => {
            let name = ctx.parsed.node_text(inner);
            ctx.events.contains_key(name)
                || ctx.outer.0.contains_key(name)
                || (ctx.has_os && ctx.bindings.contains_key(name))
        }
        "attribute" => ctx.has_os,
        "dictionary"
        | "dictionary_comprehension"
        | "binary_operator"
        | "call"
        | "assignment"
        | "named_expression"
        | "boolean_operator"
        | "conditional_expression" => has_active_env_event(ctx),
        _ => false,
    }
}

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

fn rhs_levels_and_shadowed(
    ctx: &PyBodyContext<'_, '_>,
    node: Node<'_>,
    right: Node<'_>,
) -> (FxHashMap<String, i32>, FxHashSet<String>) {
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
    (levels, shadowed)
}

pub(crate) fn eval_rhs_in_scope(ctx: &PyBodyContext<'_, '_>, node: Node<'_>, right: Node<'_>) -> i32 {
    if !may_be_rhs_env_source(ctx, right) {
        return ENV_NONE;
    }
    let (levels, shadowed) = rhs_levels_and_shadowed(ctx, node, right);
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
