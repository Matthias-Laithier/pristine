use super::super::rules::is_script_app_setting;
use super::flow::{is_env_value_expr, real_process_env, real_process_node};
use super::model::{Bindings, ScopeTable, script_state_if_any};
use super::param_pattern::destructured_keys;
use super::syntax::{is_process_env_type, property_key_name};
use crate::checks::rules::safe_1_scattered_settings::shared::NodeCache;
use crate::clients::script_calls::ScriptScopes;
use crate::syntax::{FUNCTION_KINDS, ParsedFile, line_of, named_children};
use tree_sitter::Node;

pub(crate) mod members;
pub(crate) use members::module_script_string_constants;
pub(crate) use members::{ScriptReadContext, in_operator_lines, is_script_node_read, map_get_lines};

pub(crate) fn is_destructured_env_read(
    parsed: &ParsedFile,
    node: Node<'_>,
    (left, value): (Option<Node<'_>>, Option<Node<'_>>),
    bindings: &Bindings,
    scopes: &mut ScriptScopes,
    table: &ScopeTable,
    has_env_vars: bool,
) -> bool {
    let (Some(left), Some(value)) = (left.filter(|left| left.kind() == "object_pattern"), value) else {
        return false;
    };
    let (active, _, proc_vars) = script_state_if_any(node, table, has_env_vars);
    if real_process_node(parsed, Some(value), bindings, scopes, &proc_vars) {
        return nested_process_env_keys(parsed, left)
            .into_iter()
            .any(|key| is_script_app_setting(&key, false));
    }
    let keys = destructured_keys(parsed, left);
    if real_process_env(parsed, Some(value), bindings, scopes, &proc_vars) {
        return keys.into_iter().any(|key| is_script_app_setting(&key, false));
    }
    is_env_value_expr(parsed, Some(value), bindings, scopes, &active, &proc_vars)
        && keys.into_iter().any(|key| is_script_app_setting(&key, true))
}
fn destructured_sides(node: Node<'_>) -> (Option<Node<'_>>, Option<Node<'_>>) {
    let (left_field, value_field) = if node.kind() == "variable_declarator" {
        ("name", "value")
    } else {
        ("left", "right")
    };
    (
        node.child_by_field_name(left_field),
        node.child_by_field_name(value_field),
    )
}
pub(crate) fn destructured_env_lines(
    parsed: &ParsedFile,
    bindings: &Bindings,
    scopes: &mut ScriptScopes,
    table: &ScopeTable,
    nodes: &NodeCache<'_>,
    has_env_vars: bool,
) -> Vec<usize> {
    nodes
        .nodes(&["variable_declarator", "assignment_expression"])
        .filter(|node| {
            let sides = destructured_sides(*node);
            is_destructured_env_read(parsed, *node, sides, bindings, scopes, table, has_env_vars)
        })
        .map(|node| line_of(node))
        .collect()
}
fn destructured_param_env(
    parsed: &ParsedFile,
    param: Node<'_>,
    bindings: &Bindings,
    scopes: &mut ScriptScopes,
    table: &ScopeTable,
    has_env_vars: bool,
) -> bool {
    let pattern = param
        .child_by_field_name("pattern")
        .or_else(|| param.child_by_field_name("left"));
    let Some(pattern) = pattern.filter(|pattern| pattern.kind() == "object_pattern") else {
        return false;
    };
    let default = param
        .child_by_field_name("value")
        .or_else(|| param.child_by_field_name("right"));
    let (_, proven, proc_vars) = script_state_if_any(param, table, has_env_vars);
    let is_env_param = is_process_env_type(parsed.text_of(param.child_by_field_name("type")).unwrap_or_default())
        || is_env_value_expr(parsed, default, bindings, scopes, &proven, &proc_vars);
    is_env_param
        && destructured_keys(parsed, pattern)
            .iter()
            .any(|key| is_script_app_setting(key, true))
}
pub(crate) fn destructured_param_lines(
    parsed: &ParsedFile,
    bindings: &Bindings,
    scopes: &mut ScriptScopes,
    table: &ScopeTable,
    nodes: &NodeCache<'_>,
    has_env_vars: bool,
) -> Vec<usize> {
    nodes
        .nodes(&["required_parameter", "optional_parameter", "assignment_pattern"])
        .filter_map(|param| {
            let parent = param.parent().filter(|parent| parent.kind() == "formal_parameters")?;
            let _owner = parent.parent().filter(|owner| FUNCTION_KINDS.contains(&owner.kind()))?;
            destructured_param_env(parsed, param, bindings, scopes, table, has_env_vars).then(|| line_of(param))
        })
        .collect()
}
fn env_pair_pattern<'tree>(parsed: &ParsedFile, child: Node<'tree>) -> Option<Node<'tree>> {
    (child.kind() == "pair_pattern"
        && property_key_name(parsed, child.child_by_field_name("key")).as_deref() == Some("env"))
    .then_some(())?;
    let mut value = child.child_by_field_name("value");
    if let Some(inner) = value.filter(|value| value.kind() == "assignment_pattern") {
        value = inner.child_by_field_name("left");
    }
    value.filter(|value| value.kind() == "object_pattern")
}
fn nested_process_env_keys(parsed: &ParsedFile, pattern: Node<'_>) -> Vec<String> {
    named_children(pattern)
        .into_iter()
        .find_map(|child| env_pair_pattern(parsed, child))
        .map_or_else(Vec::new, |nested| destructured_keys(parsed, nested))
}
