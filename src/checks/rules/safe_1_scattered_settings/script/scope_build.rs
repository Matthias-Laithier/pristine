use super::super::branches::script_event_order;
use super::flow::{env_expr_level, object_assign_target_and_sources};
use super::model::{
    Bindings, BuildContext, DECLARING_SCOPES, ENV_NONE, EnvState, HANDLER_KINDS, ParamContext, ScopeTable,
    ScopeTimeline, script_state_if_any,
};
use super::scope_names::{seed_named_declarations, seed_scope_declarations, seed_variable_names};
use super::scope_record::{append_to_declaring_scope, record_assignment, record_declarator, record_for_in_clear};
use super::seed_fn_param_events;
use crate::checks::rules::safe_1_scattered_settings::shared::NodeCache;
use crate::clients::script_calls::ScriptScopes;
use crate::syntax::{FUNCTION_KINDS, ParsedFile};
use rustc_hash::FxHashMap;
use tree_sitter::Node;

fn seed_function_params(
    parsed: &ParsedFile,
    bindings: &Bindings,
    scopes: &mut ScriptScopes,
    table: &mut ScopeTable,
    state: &EnvState,
    node: Node<'_>,
) -> bool {
    let (_, proven, proc_vars) = state;
    let mut param_ctx = ParamContext {
        parsed,
        bindings,
        scopes,
        proven,
        proc_vars,
    };
    let seeded = seed_fn_param_events(&mut param_ctx, node);
    let has_seeded = !seeded.is_empty();
    if let Some(timeline) = table.get_mut(&node.id()) {
        timeline.events.extend(seeded);
    }
    has_seeded
}
fn record_event(
    ctx: &mut BuildContext<'_>,
    scopes: &mut ScriptScopes,
    state: &EnvState,
    node: Node<'_>,
    declarator_owners: &FxHashMap<usize, Node<'_>>,
) -> bool {
    match ctx.parsed.kind_of(node) {
        "variable_declarator" => {
            record_declarator(ctx, scopes, node, declarator_owners.get(&node.id()).copied(), state)
        }
        "assignment_expression" | "augmented_assignment_expression" => record_assignment(ctx, scopes, node, state),
        "call_expression" => record_object_assign(ctx, scopes, node, state),
        "for_in_statement" => {
            record_for_in_clear(ctx, node, state);
            false
        }
        _ => false,
    }
}
fn collect_script_events<'tree>(parsed: &ParsedFile, nodes: &NodeCache<'tree>) -> Vec<Node<'tree>> {
    let has_assign = parsed.text.contains("assign");
    let mut kinds: Vec<&'static str> = FUNCTION_KINDS.to_vec();
    kinds.extend(
        HANDLER_KINDS
            .split(' ')
            .filter(|k| has_assign || *k != "call_expression"),
    );
    let mut events: Vec<Node<'tree>> = nodes
        .nodes(&kinds)
        .filter(|node| {
            parsed.kind_of(*node) != "call_expression" || object_assign_target_and_sources(parsed, *node).is_some()
        })
        .collect();
    events.sort_by_key(|node| script_event_order(*node));
    events
}
fn process_script_event(
    parsed: &ParsedFile,
    bindings: &Bindings,
    scopes: &mut ScriptScopes,
    table: &mut ScopeTable,
    node: Node<'_>,
    has_entries: bool,
    owners: &FxHashMap<usize, Node<'_>>,
) -> bool {
    let state = script_state_if_any(node, table, has_entries);
    if FUNCTION_KINDS.contains(&parsed.kind_of(node)) {
        return seed_function_params(parsed, bindings, scopes, table, &state, node);
    }
    let mut ctx = BuildContext {
        parsed,
        bindings,
        table,
    };
    record_event(&mut ctx, scopes, &state, node, owners)
}
pub(crate) fn build_script_scopes(
    parsed: &ParsedFile,
    bindings: &Bindings,
    scopes: &mut ScriptScopes,
    nodes: &NodeCache<'_>,
) -> ScopeTable {
    let mut table: ScopeTable = FxHashMap::default();
    for scope in nodes.nodes(DECLARING_SCOPES) {
        table.insert(scope.id(), ScopeTimeline::default());
    }
    for scope in nodes.nodes(DECLARING_SCOPES) {
        seed_scope_declarations(parsed, &mut table, scope);
    }
    let owners = seed_variable_names(parsed, &mut table, nodes);
    seed_named_declarations(parsed, &mut table, nodes);
    let mut has_entries = false;
    for node in collect_script_events(parsed, nodes) {
        has_entries |= process_script_event(parsed, bindings, scopes, &mut table, node, has_entries, &owners);
    }
    table
}

fn max_source_level(
    ctx: &BuildContext<'_>,
    scopes: &mut ScriptScopes,
    sources: Vec<Node<'_>>,
    state: &EnvState,
) -> i32 {
    let (active, proven, proc_vars) = state;
    sources
        .into_iter()
        .map(|source| {
            env_expr_level(
                ctx.parsed,
                Some(source),
                ctx.bindings,
                scopes,
                active,
                proven,
                proc_vars,
            )
        })
        .max()
        .unwrap_or_default()
}
pub(crate) fn record_object_assign(
    ctx: &mut BuildContext<'_>,
    scopes: &mut ScriptScopes,
    node: Node<'_>,
    state: &EnvState,
) -> bool {
    let Some((name, sources)) = object_assign_target_and_sources(ctx.parsed, node) else {
        return false;
    };
    let level = max_source_level(ctx, scopes, sources, state);
    if level > ENV_NONE {
        append_to_declaring_scope(node, &name, ctx.table, node.end_byte(), level, false);
        return true;
    }
    false
}
