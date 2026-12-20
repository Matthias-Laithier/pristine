mod callbacks;

use super::super::rules::SCRIPT_ENV_PARAM_NAMES;
use super::flow::is_env_value_expr;
use super::model::{ENV_INFERRED, ENV_NONE, ENV_PROVEN, ParamContext, SCRIPT_NON_MAPPING_LITERALS, ScopeEvents};
use super::param_pattern::{
    destructured_param_entries, destructured_rest_alias, extract_script_param, param_object_pattern,
};
use super::syntax::{is_js_env_annotation, is_process_env_type, unwrap_script_expr};
use crate::syntax::named_children;
use callbacks::is_inferred_callback;
use tree_sitter::Node;

fn is_env_default(ctx: &mut ParamContext<'_>, default: Option<Node<'_>>) -> bool {
    is_env_value_expr(
        ctx.parsed,
        default,
        ctx.bindings,
        &mut *ctx.scopes,
        ctx.proven,
        ctx.proc_vars,
    )
}

fn script_param_env_level(
    ctx: &mut ParamContext<'_>,
    name: &str,
    annotation: Option<&str>,
    default: Option<Node<'_>>,
) -> i32 {
    if is_env_default(ctx, default) || annotation.is_some_and(is_process_env_type) {
        return ENV_PROVEN;
    }
    if !SCRIPT_ENV_PARAM_NAMES.contains(&name) {
        return ENV_NONE;
    }
    let inner_default = unwrap_script_expr(default);
    if annotation.is_none()
        && inner_default.is_some_and(|default| SCRIPT_NON_MAPPING_LITERALS.contains(&default.kind()))
    {
        return ENV_NONE;
    }
    if annotation.is_none() || annotation.is_some_and(is_js_env_annotation) {
        ENV_INFERRED
    } else {
        ENV_NONE
    }
}

fn destructured_entry_level(
    ctx: &mut ParamContext<'_>,
    property: &str,
    property_annotation: Option<&str>,
    property_default: Option<Node<'_>>,
) -> i32 {
    if is_env_default(ctx, property_default) || property_annotation.is_some_and(is_process_env_type) {
        return ENV_PROVEN;
    }
    if SCRIPT_ENV_PARAM_NAMES.contains(&property) && property_annotation.is_some_and(is_js_env_annotation) {
        ENV_INFERRED
    } else {
        ENV_NONE
    }
}

fn seed_rest_param(ctx: &mut ParamContext<'_>, param: Node<'_>, events: &mut ScopeEvents) {
    let Some(pattern) = param_object_pattern(param) else {
        return;
    };
    let Some(rest) = destructured_rest_alias(ctx.parsed, pattern) else {
        return;
    };
    let default = param
        .child_by_field_name("value")
        .or_else(|| param.child_by_field_name("right"));
    if is_process_env_type(
        ctx.parsed
            .text_of(param.child_by_field_name("type"))
            .unwrap_or_default(),
    ) || is_env_default(ctx, default)
    {
        events.insert(rest, vec![(0usize, None, Vec::new(), ENV_PROVEN)]);
    }
}

fn seed_named_param(
    ctx: &mut ParamContext<'_>,
    name: String,
    annotation: Option<String>,
    default: Option<Node<'_>>,
    inferred_cb: bool,
    events: &mut ScopeEvents,
) {
    if annotation.is_none() && inferred_cb && !is_env_default(ctx, default) {
        return;
    }
    let level = script_param_env_level(ctx, &name, annotation.as_deref(), default);
    if level > ENV_NONE {
        events.insert(name, vec![(0usize, None, Vec::new(), level)]);
    }
}

fn seed_single_param(ctx: &mut ParamContext<'_>, param: Node<'_>, inferred_cb: bool, events: &mut ScopeEvents) {
    let (name, annotation, default) = extract_script_param(ctx.parsed, param);
    if let Some(name) = name {
        seed_named_param(ctx, name, annotation, default, inferred_cb, events);
        return;
    }
    for (local, property, property_annotation, property_default) in destructured_param_entries(ctx.parsed, param) {
        let level = destructured_entry_level(ctx, &property, property_annotation.as_deref(), property_default);
        if level > ENV_NONE {
            events.insert(local, vec![(0usize, None, Vec::new(), level)]);
        }
    }
    seed_rest_param(ctx, param, events);
}

pub(crate) fn seed_fn_param_events(ctx: &mut ParamContext<'_>, function: Node<'_>) -> ScopeEvents {
    let mut events = ScopeEvents::default();
    let params = function
        .child_by_field_name("parameters")
        .or_else(|| function.child_by_field_name("parameter"));
    let Some(params) = params else {
        return events;
    };
    let inferred_cb = is_inferred_callback(ctx.parsed, function);
    let param_nodes = match params.kind() {
        "formal_parameters" => named_children(params),
        _ => vec![params],
    };
    for param in param_nodes {
        seed_single_param(ctx, param, inferred_cb, &mut events);
    }
    events
}
