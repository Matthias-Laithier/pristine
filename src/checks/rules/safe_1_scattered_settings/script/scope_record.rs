use super::flow::{env_expr_level, real_process_node};
use super::model::{BuildContext, ENV_NONE, ENV_PROVEN, EnvState, LOGICAL_ASSIGN_OPS};
use super::param_pattern::{destructured_env_alias, destructured_rest_alias};
pub(crate) use super::scope_names::{
    all_script_env_names, append_to_declaring_scope, has_any_env_vars, is_script_locally_shadowed,
    record_loop_scoped_clear,
};
use crate::clients::script_calls::{ScriptScopes, bound_names};
use crate::syntax::fields::{child_by_field_id, field_ids};
use tree_sitter::Node;

fn object_pattern_target(
    ctx: &BuildContext<'_>,
    scopes: &mut ScriptScopes,
    left: Node<'_>,
    value: Option<Node<'_>>,
    state: &EnvState,
) -> (Option<String>, i32) {
    if ctx.parsed.kind_of(left) != "object_pattern" {
        return (None, ENV_NONE);
    }
    let (active, proven, proc_vars) = state;
    if real_process_node(ctx.parsed, value, ctx.bindings, scopes, proc_vars) {
        return (destructured_env_alias(ctx.parsed, left), ENV_PROVEN);
    }
    let level = env_expr_level(ctx.parsed, value, ctx.bindings, scopes, active, proven, proc_vars);
    if level > ENV_NONE {
        return (destructured_rest_alias(ctx.parsed, left), level);
    }
    (None, ENV_NONE)
}

pub(crate) fn record_pattern_assignment(
    ctx: &mut BuildContext<'_>,
    scopes: &mut ScriptScopes,
    node: Node<'_>,
    left: Node<'_>,
    right: Option<Node<'_>>,
    state: &EnvState,
) -> bool {
    let (alias, level) = object_pattern_target(ctx, scopes, left, right, state);
    for bound in bound_names(ctx.parsed, Some(left)) {
        let bound_level = if Some(&bound) == alias.as_ref() {
            level
        } else {
            ENV_NONE
        };
        append_to_declaring_scope(node, &bound, ctx.table, node.end_byte(), bound_level, false);
    }
    level > ENV_NONE
}

fn record_assigned_value(
    ctx: &mut BuildContext<'_>,
    scopes: &mut ScriptScopes,
    node: Node<'_>,
    left: Node<'_>,
    right: Option<Node<'_>>,
    state: &EnvState,
    is_aug: bool,
) -> bool {
    let name = ctx.parsed.node_text(left);
    let (active, proven, proc_vars) = state;
    let level = env_expr_level(ctx.parsed, right, ctx.bindings, scopes, active, proven, proc_vars);
    let is_proc = real_process_node(ctx.parsed, right, ctx.bindings, scopes, proc_vars);
    if !(is_aug && level == ENV_NONE && !is_proc) {
        append_to_declaring_scope(node, name, ctx.table, node.end_byte(), level, is_proc);
    }
    level > ENV_NONE || is_proc
}

pub(crate) fn record_assignment(
    ctx: &mut BuildContext<'_>,
    scopes: &mut ScriptScopes,
    node: Node<'_>,
    state: &EnvState,
) -> bool {
    let fields = field_ids(ctx.parsed.language);
    let is_aug = ctx.parsed.kind_of(node) == "augmented_assignment_expression";
    let is_logical = LOGICAL_ASSIGN_OPS.contains(
        &ctx.parsed
            .text_of(child_by_field_id(node, fields.operator))
            .unwrap_or_default(),
    );
    if is_aug && !is_logical {
        return false;
    }
    let right = child_by_field_id(node, fields.right);
    let Some(left) = child_by_field_id(node, fields.left) else {
        return false;
    };
    if ctx.parsed.kind_of(left) != "identifier" {
        return !is_aug && record_pattern_assignment(ctx, scopes, node, left, right, state);
    }
    record_assigned_value(ctx, scopes, node, left, right, state, is_aug)
}

fn record_pattern_declaration(
    ctx: &mut BuildContext<'_>,
    scopes: &mut ScriptScopes,
    node: Node<'_>,
    owner: Node<'_>,
    left: Node<'_>,
    value: Option<Node<'_>>,
    state: &EnvState,
) -> bool {
    let (alias, level) = object_pattern_target(ctx, scopes, left, value, state);
    let Some(timeline) = ctx.table.get_mut(&owner.id()) else {
        return false;
    };
    for bound in bound_names(ctx.parsed, Some(left)) {
        let bound_level = if Some(&bound) == alias.as_ref() {
            level
        } else {
            ENV_NONE
        };
        timeline.record(node, owner, &bound, node.end_byte(), bound_level, false);
    }
    level > ENV_NONE
}

fn record_named_declaration(
    ctx: &mut BuildContext<'_>,
    scopes: &mut ScriptScopes,
    node: Node<'_>,
    owner: Node<'_>,
    left: Node<'_>,
    value: Option<Node<'_>>,
    state: &EnvState,
) -> bool {
    let name = ctx.parsed.node_text(left).to_string();
    let (active, proven, proc_vars) = state;
    let level = env_expr_level(ctx.parsed, value, ctx.bindings, scopes, active, proven, proc_vars);
    let is_proc = real_process_node(ctx.parsed, value, ctx.bindings, scopes, proc_vars);
    if let Some(timeline) = ctx.table.get_mut(&owner.id()) {
        timeline.record(node, owner, &name, node.end_byte(), level, is_proc);
    }
    level > ENV_NONE || is_proc
}

pub(crate) fn record_declarator(
    ctx: &mut BuildContext<'_>,
    scopes: &mut ScriptScopes,
    node: Node<'_>,
    owner: Option<Node<'_>>,
    state: &EnvState,
) -> bool {
    let Some(owner) = owner else {
        return false;
    };
    if !ctx.table.contains_key(&owner.id()) {
        return false;
    }
    let fields = field_ids(ctx.parsed.language);
    let Some(left) = child_by_field_id(node, fields.name) else {
        return false;
    };
    let value = child_by_field_id(node, fields.value);
    if ctx.parsed.kind_of(left) != "identifier" {
        return record_pattern_declaration(ctx, scopes, node, owner, left, value, state);
    }
    record_named_declaration(ctx, scopes, node, owner, left, value, state)
}

pub(crate) fn record_for_in_clear(ctx: &mut BuildContext<'_>, node: Node<'_>, state: &EnvState) {
    let fields = field_ids(ctx.parsed.language);
    let kind = ctx.parsed.text_of(child_by_field_id(node, fields.kind));
    if !matches!(kind, None | Some("var")) {
        return;
    }
    let Some(left) = child_by_field_id(node, fields.left) else {
        return;
    };
    let body = child_by_field_id(node, fields.body);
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
