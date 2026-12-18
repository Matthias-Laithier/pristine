use super::super::branches::script_event_order;
use super::flow::{env_expr_level, object_assign_target_and_sources};
use super::imports::owner_scope;
use super::model::{
    Bindings, BuildContext, DECLARING_SCOPES, ENV_NONE, EnvState, HANDLER_KINDS, ParamContext, ScopeTable,
    ScopeTimeline, script_state_at,
};
use super::scope_record::{append_to_declaring_scope, record_assignment, record_declarator, record_loop_scoped_clear};
use super::seed_fn_param_events;
use crate::checks::boundaries::data_flow::scattered_settings::shared::NodeCache;
use crate::clients::script_calls::{ScriptScopes, bound_names};
use crate::syntax::{FUNCTION_KINDS, ParsedFile};
use rustc_hash::FxHashMap;
use tree_sitter::Node;

fn declaration_target(scope: Node<'_>) -> Option<Node<'_>> {
    if FUNCTION_KINDS.contains(&scope.kind()) {
        return scope
            .child_by_field_name("parameters")
            .or_else(|| scope.child_by_field_name("parameter"));
    }
    let field = match scope.kind() {
        "catch_clause" => "parameter",
        "for_in_statement" => "left",
        _ => return None,
    };
    scope.child_by_field_name(field)
}
fn seed_scope_declarations(parsed: &ParsedFile, table: &mut ScopeTable, scope: Node<'_>) {
    let for_kind = if scope.kind() == "for_in_statement" {
        parsed.text_of(scope.child_by_field_name("kind"))
    } else {
        Some("")
    };
    let owner = if for_kind == Some("var") {
        owner_scope(scope, true)
    } else {
        for_kind.map(|_| scope)
    };
    if let Some(timeline) = owner.and_then(|owner| table.get_mut(&owner.id())) {
        timeline.declared.extend(bound_names(parsed, declaration_target(scope)));
    }
}
fn seed_variable_names(parsed: &ParsedFile, table: &mut ScopeTable, nodes: &NodeCache<'_>) {
    for declaration in nodes.nodes(&["variable_declarator"]) {
        let is_var = declaration
            .parent()
            .is_some_and(|parent| parent.kind() == "variable_declaration");
        let Some(timeline) = owner_scope(declaration, is_var).and_then(|owner| table.get_mut(&owner.id())) else {
            continue;
        };
        timeline
            .declared
            .extend(bound_names(parsed, declaration.child_by_field_name("name")));
    }
}
fn seed_named_declarations(parsed: &ParsedFile, table: &mut ScopeTable, nodes: &NodeCache<'_>) {
    for named in nodes.nodes(&["function_declaration", "class_declaration"]) {
        let Some(timeline) = owner_scope(named, false).and_then(|owner| table.get_mut(&owner.id())) else {
            continue;
        };
        timeline
            .declared
            .extend(bound_names(parsed, named.child_by_field_name("name")));
    }
}
fn seed_function_params(
    parsed: &ParsedFile,
    bindings: &Bindings,
    scopes: &mut ScriptScopes,
    table: &mut ScopeTable,
    state: &EnvState,
    node: Node<'_>,
) {
    let (_, proven, proc_vars) = state;
    let mut param_ctx = ParamContext {
        parsed,
        bindings,
        scopes,
        proven,
        proc_vars,
    };
    let seeded = seed_fn_param_events(&mut param_ctx, node);
    if let Some(timeline) = table.get_mut(&node.id()) {
        timeline.events.extend(seeded);
    }
}
fn record_event(
    parsed: &ParsedFile,
    bindings: &Bindings,
    scopes: &mut ScriptScopes,
    table: &mut ScopeTable,
    state: &EnvState,
    node: Node<'_>,
) {
    let mut ctx = BuildContext {
        parsed,
        bindings,
        table,
    };
    match node.kind() {
        "variable_declarator" => record_declarator(&mut ctx, scopes, node, state),
        "assignment_expression" | "augmented_assignment_expression" => record_assignment(&mut ctx, scopes, node, state),
        "call_expression" => record_object_assign(&mut ctx, scopes, node, state),
        "for_in_statement" => record_for_in_clear(&mut ctx, node, state),
        _ => {}
    }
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
    seed_variable_names(parsed, &mut table, nodes);
    seed_named_declarations(parsed, &mut table, nodes);
    let mut kinds: Vec<&'static str> = FUNCTION_KINDS.to_vec();
    kinds.extend(HANDLER_KINDS.split(' '));
    let mut events: Vec<Node<'_>> = nodes.nodes(&kinds).collect();
    events.sort_by_key(|node| script_event_order(*node));
    for node in events {
        let state = script_state_at(node, &table);
        if FUNCTION_KINDS.contains(&node.kind()) {
            seed_function_params(parsed, bindings, scopes, &mut table, &state, node);
        } else {
            record_event(parsed, bindings, scopes, &mut table, &state, node);
        }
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
) {
    let Some((name, sources)) = object_assign_target_and_sources(ctx.parsed, node) else {
        return;
    };
    let level = max_source_level(ctx, scopes, sources, state);
    if level > ENV_NONE {
        append_to_declaring_scope(node, &name, ctx.table, node.end_byte(), level, false);
    }
}
pub(crate) fn record_for_in_clear(ctx: &mut BuildContext<'_>, node: Node<'_>, state: &EnvState) {
    let kind = ctx.parsed.text_of(node.child_by_field_name("kind"));
    if !matches!(kind, None | Some("var")) {
        return;
    }
    let Some(left) = node.child_by_field_name("left") else {
        return;
    };
    let body = node.child_by_field_name("body");
    let start = body.map_or(left.end_byte(), |body| body.start_byte());
    let (_, proven, proc_vars) = state;
    for bound in bound_names(ctx.parsed, Some(left)) {
        if let Some(body) = body
            && (proven.contains(&bound) || proc_vars.contains(&bound))
        {
            record_loop_scoped_clear(node, &bound, ctx.table, start, body);
        } else {
            append_to_declaring_scope(node, &bound, ctx.table, start, ENV_NONE, false);
        }
    }
}
