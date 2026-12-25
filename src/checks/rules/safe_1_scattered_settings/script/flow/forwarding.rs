use super::super::super::rules::{is_command_runner_callee, is_settings_module_target, is_subprocess_callee};
use super::super::imports::{namespace_and_cjs_sources, resolved_callee_source};
use super::super::model::{Bindings, NameSet, ScopeTable, ScriptSources, script_state_if_any};
use super::super::model::{OBJECT_WRAP_CALLS, SAFE_OBJECT_CALLS};
use super::super::syntax::{normalized_callee, property_key_name, unwrap_script_expr};
use super::is_env_value_expr;
use crate::checks::boundaries::data_flow::common::first_non_comment_child;
use crate::checks::rules::safe_1_scattered_settings::shared::NodeCache;
use crate::clients::script_calls::ScriptScopes;
use crate::syntax::{ParsedFile, line_of, named_children};
use tree_sitter::Node;

fn object_property_values<'tree>(
    parsed: &ParsedFile,
    inner: Node<'tree>,
    exempt_env_prop: bool,
) -> Vec<Option<Node<'tree>>> {
    named_children(inner)
        .into_iter()
        .filter(|property| matches!(property.kind(), "shorthand_property_identifier" | "pair"))
        .filter(|property| !exempt_env_prop || property_name(parsed, *property).as_deref() != Some("env"))
        .map(|property| {
            if property.kind() == "shorthand_property_identifier" {
                Some(property)
            } else {
                property.child_by_field_name("value")
            }
        })
        .collect()
}
pub(crate) fn forwarded_exprs<'tree>(
    parsed: &ParsedFile,
    call: Node<'tree>,
    exempt_env_prop: bool,
) -> Vec<Option<Node<'tree>>> {
    let Some(args) = call.child_by_field_name("arguments") else {
        return Vec::new();
    };
    let mut values = Vec::new();
    for arg in named_children(args) {
        values.push(Some(arg));
        if let Some(inner) = unwrap_script_expr(Some(arg))
            && inner.kind() == "object"
        {
            values.extend(object_property_values(parsed, inner, exempt_env_prop));
        }
    }
    values
}
pub(crate) fn property_name(parsed: &ParsedFile, property: Node<'_>) -> Option<String> {
    match property.kind() {
        "shorthand_property_identifier" => parsed.text_of(Some(property)).map(str::to_string),
        "pair" => property_key_name(parsed, property.child_by_field_name("key")),
        _ => None,
    }
}
pub(crate) fn effective_callee_node<'tree>(parsed: &ParsedFile, call: Node<'tree>) -> Option<Node<'tree>> {
    let function = unwrap_script_expr(
        call.child_by_field_name("function")
            .or_else(|| call.child_by_field_name("constructor")),
    )?;
    if function.kind() != "call_expression" {
        return Some(function);
    }
    let outer = normalized_callee(parsed, function.child_by_field_name("function"));
    if outer != "promisify" && !outer.ends_with(".promisify") {
        return Some(function);
    }
    let args = function.child_by_field_name("arguments");
    args.and_then(|args| first_non_comment_child(args))
        .and_then(|inner| unwrap_script_expr(Some(inner)))
        .or(Some(function))
}
pub(crate) fn strip_call_apply(callee: &str) -> &str {
    callee
        .strip_suffix(".call")
        .or_else(|| callee.strip_suffix(".apply"))
        .unwrap_or(callee)
}
pub(crate) fn is_exempt_script_forward(
    parsed: &ParsedFile,
    call: Node<'_>,
    callee: &str,
    scopes: &mut ScriptScopes,
    sources: &ScriptSources<'_>,
) -> bool {
    let base_callee = strip_call_apply(callee);
    let head = base_callee.split('.').next().unwrap_or_default();
    let (qualified, is_namespace) = resolved_callee_source(parsed, call, head, scopes, sources);
    SAFE_OBJECT_CALLS.split(' ').any(|candidate| candidate == callee)
        || OBJECT_WRAP_CALLS.contains(&callee)
        || is_subprocess_callee(base_callee, qualified.as_deref())
        || is_settings_module_target(qualified.as_deref(), '/', is_namespace)
}
pub(crate) fn passes_env(
    parsed: &ParsedFile,
    call: Node<'_>,
    values: &[Option<Node<'_>>],
    bindings: &Bindings,
    scopes: &mut ScriptScopes,
    table: &ScopeTable,
    has_env_vars: bool,
) -> bool {
    let (_, proven, proc_vars) = script_state_if_any(call, table, has_env_vars);
    values
        .iter()
        .any(|expression| is_env_value_expr(parsed, *expression, bindings, scopes, &proven, &proc_vars))
}
fn forwarded_call_line(
    parsed: &ParsedFile,
    call: Node<'_>,
    bindings: &Bindings,
    scopes: &mut ScriptScopes,
    (table, has_env_vars): (&ScopeTable, bool),
    sources: &ScriptSources<'_>,
    names: (&NameSet, &NameSet),
) -> Option<usize> {
    let callee = effective_callee_node(parsed, call)
        .map(|node| normalized_callee(parsed, Some(node)))
        .unwrap_or_default();
    let exempt_env_prop = is_command_runner_callee(strip_call_apply(&callee));
    let values = forwarded_exprs(parsed, call, exempt_env_prop);
    values
        .iter()
        .any(|value| is_env_value_expr(parsed, *value, bindings, scopes, names.0, names.1))
        .then_some(())?;
    (!is_exempt_script_forward(parsed, call, &callee, scopes, sources)).then_some(())?;
    passes_env(parsed, call, &values, bindings, scopes, table, has_env_vars).then(|| line_of(call))
}
fn build_script_sources<'a>(
    bindings: &'a Bindings,
    namespaces: &'a NameSet,
    cjs: &'a super::super::model::CjsSourceTable,
    declared_by_scope: &'a super::super::model::ScopeNames,
) -> ScriptSources<'a> {
    ScriptSources {
        bindings,
        namespaces,
        cjs,
        declared_by_scope,
    }
}
pub(crate) fn forwarded_process_env_lines(
    parsed: &ParsedFile,
    bindings: &Bindings,
    scopes: &mut ScriptScopes,
    state: (&ScopeTable, bool),
    nodes: &NodeCache<'_>,
    env_names: &NameSet,
    proc_names: &NameSet,
) -> Vec<usize> {
    let (table, _) = state;
    let (namespaces, cjs) = namespace_and_cjs_sources(parsed, nodes);
    let declared_by_scope = table
        .iter()
        .map(|(scope_id, timeline)| (*scope_id, timeline.declared.clone()))
        .collect();
    let sources = build_script_sources(bindings, &namespaces, &cjs, &declared_by_scope);
    let names = (env_names, proc_names);
    nodes
        .nodes(&["call_expression"])
        .chain(nodes.nodes(&["new_expression"]))
        .filter_map(|call| forwarded_call_line(parsed, call, bindings, scopes, state, &sources, names))
        .collect()
}
