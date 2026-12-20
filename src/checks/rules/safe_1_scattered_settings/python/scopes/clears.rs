use super::super::flow_forwarding::split_local_import_targets;
use super::super::syntax::{bound_identifiers, with_bound_names};
use super::super::types::{ENV_NONE, ENV_PROVEN};
use super::context::{PyBodyContext, clear_window_and_cap, record_py_env_level};
use crate::checks::rules::safe_1_scattered_settings::shared::{cap_branch_entries, latest_entry_before};
use rustc_hash::FxHashSet;
use tree_sitter::Node;

pub(crate) fn record_py_clear(
    ctx: &mut PyBodyContext<'_, '_>,
    node: Node<'_>,
    bound: &str,
    start_byte: usize,
    mark_declared: bool,
) {
    if bound.is_empty() {
        return;
    }
    if mark_declared {
        ctx.mark_local(bound);
    }
    let needs_event = !mark_declared
        || ctx.nonlocal_names.contains(bound)
        || ctx.events.contains_key(bound)
        || (ctx.body.kind() == "module" && ctx.bindings.contains_key(bound));
    if !needs_event {
        return;
    }
    let (expiry, skips, cap_range) = clear_window_and_cap(ctx, node, bound);
    let mut entries = ctx.events.remove(bound).unwrap_or_default();
    if let Some(range) = cap_range {
        entries = cap_branch_entries(&entries, Some(range), start_byte);
    }
    entries.push((start_byte, expiry, skips, ENV_NONE));
    ctx.events.insert(bound.to_string(), entries);
}

pub(crate) fn record_py_clears(
    ctx: &mut PyBodyContext<'_, '_>,
    node: Node<'_>,
    names: &FxHashSet<String>,
    start_byte: usize,
    mark_declared: bool,
) {
    for bound in names {
        record_py_clear(ctx, node, bound, start_byte, mark_declared);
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
            record_py_clear(ctx, node, &bound, start, true);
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
        record_py_clear(ctx, node, name, node.start_byte(), true);
    }
}
