use super::super::super::rules::is_script_app_setting;
use super::super::flow::{could_be_process_env, is_env_value_expr, real_process_env};
use super::super::model::{Bindings, EnvState, MAP_LOOKUP_METHODS, NameSet, ScopeTable, script_state_if_any};
use super::super::scope_record::is_script_locally_shadowed;
use super::super::syntax::{member_or_subscript_key, unwrap_script_expr};
use crate::checks::boundaries::data_flow::common::{first_non_comment_child, script_string_literal};
use crate::checks::rules::safe_1_scattered_settings::shared::NodeCache;
use crate::clients::script_calls::ScriptScopes;
use crate::syntax::{ParsedFile, line_of};
use rustc_hash::FxHashMap;
use tree_sitter::Node;

pub(crate) fn resolved_script_key(
    parsed: &ParsedFile,
    key_node: Option<Node<'_>>,
    constants: &Bindings,
    table: &ScopeTable,
) -> Option<String> {
    let inner = unwrap_script_expr(key_node)?;
    script_string_literal(parsed, Some(inner)).or_else(|| {
        let name = parsed.node_text(inner);
        (inner.kind() == "identifier"
            && constants.contains_key(name)
            && !is_script_locally_shadowed(inner, name, table))
        .then(|| constants.get(name).cloned())
        .flatten()
    })
}
fn map_call_subject_and_key<'tree>(
    parsed: &ParsedFile,
    call: Node<'tree>,
    constants: &Bindings,
    table: &ScopeTable,
) -> Option<(Node<'tree>, String)> {
    let function = call
        .child_by_field_name("function")
        .filter(|function| function.kind() == "member_expression")?;
    let property = parsed.text_of(function.child_by_field_name("property"))?;
    MAP_LOOKUP_METHODS.contains(&property).then_some(())?;
    let args = call.child_by_field_name("arguments")?;
    let first = first_non_comment_child(args)?;
    let key = resolved_script_key(parsed, Some(first), constants, table)?;
    Some((function.child_by_field_name("object")?, key))
}
pub(crate) fn map_get_lines(
    parsed: &ParsedFile,
    bindings: &Bindings,
    scopes: &mut ScriptScopes,
    table: &ScopeTable,
    constants: &Bindings,
    nodes: &NodeCache<'_>,
    has_env_vars: bool,
) -> Vec<usize> {
    nodes
        .nodes(&["call_expression"])
        .filter_map(|call| {
            let (object, key) = map_call_subject_and_key(parsed, call, constants, table)?;
            let (active, _, proc_vars) = script_state_if_any(call, table, has_env_vars);
            (is_script_app_setting(&key, true)
                && is_env_value_expr(parsed, Some(object), bindings, scopes, &active, &proc_vars))
            .then(|| line_of(call))
        })
        .collect()
}
#[derive(Clone, Copy)]
pub(crate) struct ScriptReadContext<'a> {
    pub(crate) has_env_vars: bool,
    pub(crate) env_names: &'a NameSet,
    pub(crate) proc_names: &'a NameSet,
}
fn shadowed_index(node: Node<'_>, parsed: &ParsedFile, table: &ScopeTable, constants: &Bindings) -> bool {
    (node.kind() == "subscript_expression")
        .then(|| unwrap_script_expr(node.child_by_field_name("index")))
        .flatten()
        .filter(|index| index.kind() == "identifier")
        .is_some_and(|index| {
            let name = parsed.node_text(index);
            constants.contains_key(name) && is_script_locally_shadowed(index, name, table)
        })
}
fn read_source_ok(
    parsed: &ParsedFile,
    object: Node<'_>,
    bindings: &Bindings,
    scopes: &mut ScriptScopes,
    names: (&NameSet, &NameSet),
    upper_setting: bool,
    has_env_vars: bool,
) -> bool {
    let (env_names, proc_names) = names;
    ((upper_setting && has_env_vars) || could_be_process_env(parsed, Some(object), bindings))
        && is_env_value_expr(parsed, Some(object), bindings, scopes, env_names, proc_names)
}
fn deep_read(
    parsed: &ParsedFile,
    object: Node<'_>,
    key: &str,
    bindings: &Bindings,
    scopes: &mut ScriptScopes,
    state: &EnvState,
    upper_setting: bool,
) -> bool {
    let (active, _, proc_vars) = state;
    (real_process_env(parsed, Some(object), bindings, scopes, proc_vars) && is_script_app_setting(key, false))
        || (upper_setting && is_env_value_expr(parsed, Some(object), bindings, scopes, active, proc_vars))
}
pub(crate) fn is_script_node_read(
    parsed: &ParsedFile,
    node: Node<'_>,
    bindings: &Bindings,
    scopes: &mut ScriptScopes,
    table: &ScopeTable,
    constants: &Bindings,
    context: ScriptReadContext<'_>,
) -> bool {
    let is_shadowed_key = shadowed_index(node, parsed, table, constants);
    let Some((object, key)) = member_or_subscript_key(parsed, node, Some(constants), is_shadowed_key) else {
        return false;
    };
    if !is_script_app_setting(&key, true)
        || !read_source_ok(
            parsed,
            object,
            bindings,
            scopes,
            (context.env_names, context.proc_names),
            true,
            context.has_env_vars,
        )
    {
        return false;
    }
    let state = script_state_if_any(node, table, context.has_env_vars);
    deep_read(parsed, object, &key, bindings, scopes, &state, true)
}
pub(crate) fn in_operator_lines(
    parsed: &ParsedFile,
    bindings: &Bindings,
    scopes: &mut ScriptScopes,
    table: &ScopeTable,
    constants: &Bindings,
    nodes: &NodeCache<'_>,
    has_env_vars: bool,
) -> Vec<usize> {
    nodes
        .nodes(&["binary_expression"])
        .filter_map(|expression| {
            if parsed.text_of(expression.child_by_field_name("operator")) != Some("in") {
                return None;
            }
            let key = resolved_script_key(parsed, expression.child_by_field_name("left"), constants, table)?;
            let (active, _, proc_vars) = script_state_if_any(expression, table, has_env_vars);
            let right = expression.child_by_field_name("right");
            ((real_process_env(parsed, right, bindings, scopes, &proc_vars) && is_script_app_setting(&key, false))
                || (is_script_app_setting(&key, true)
                    && is_env_value_expr(parsed, right, bindings, scopes, &active, &proc_vars)))
            .then(|| line_of(expression))
        })
        .collect()
}

pub(crate) fn module_script_string_constants(parsed: &ParsedFile, nodes: &NodeCache<'_>) -> Bindings {
    let mut constants = FxHashMap::default();
    for declaration in nodes.nodes(&["variable_declarator"]) {
        if !is_top_level_const(parsed, declaration) {
            continue;
        }
        let left = declaration.child_by_field_name("name");
        let value = script_string_literal(parsed, unwrap_script_expr(declaration.child_by_field_name("value")));
        if let (Some(left), Some(value)) = (left, value)
            && left.kind() == "identifier"
        {
            constants.insert(parsed.node_text(left).to_string(), value);
        }
    }
    constants
}
pub(crate) fn is_top_level_const(parsed: &ParsedFile, declaration: Node<'_>) -> bool {
    let Some(parent) = declaration
        .parent()
        .filter(|parent| parent.kind() == "lexical_declaration")
    else {
        return false;
    };
    if !parsed.text_of(Some(parent)).unwrap_or_default().starts_with("const") {
        return false;
    }
    let Some(owner) = parent.parent() else {
        return false;
    };
    owner.kind() == "program"
        || (owner.kind() == "export_statement" && owner.parent().is_some_and(|grand| grand.kind() == "program"))
}
