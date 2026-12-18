use super::model::{
    Bindings, ENV_INFERRED, ENV_NONE, ENV_PROVEN, FALLBACK_OPERATORS, NameSet, OBJECT_ASSIGN_MIN_ARGS,
    OBJECT_WRAP_CALLS, SCRIPT_ASSIGN_KINDS,
};
use super::syntax::{normalized_callee, unwrap_script_expr};
use crate::checks::boundaries::data_flow::common::{first_non_comment_child, non_comment_children, spread_children};
use crate::clients::script_calls::ScriptScopes;
use crate::syntax::ParsedFile;
use tree_sitter::Node;

pub(crate) mod forwarding;
mod process;

pub(crate) use forwarding::forwarded_process_env_lines;
pub(crate) use process::{could_be_process_env, real_process_env, real_process_node};

pub(crate) fn call_composite_children<'tree>(parsed: &ParsedFile, call: Node<'tree>) -> Vec<Node<'tree>> {
    let callee = normalized_callee(parsed, call.child_by_field_name("function"));
    let Some(args) = call.child_by_field_name("arguments") else {
        return Vec::new();
    };
    if OBJECT_WRAP_CALLS.contains(&callee.as_str()) {
        return non_comment_children(args);
    }
    if callee == "Object.fromEntries"
        && let Some(first) = first_non_comment_child(args)
    {
        return vec![unwrap_entries_call(parsed, first)];
    }
    Vec::new()
}

pub(crate) fn unwrap_entries_call<'tree>(parsed: &ParsedFile, node: Node<'tree>) -> Node<'tree> {
    let inner = unwrap_script_expr(Some(node)).unwrap_or(node);
    if inner.kind() != "call_expression"
        || normalized_callee(parsed, inner.child_by_field_name("function")) != "Object.entries"
    {
        return node;
    }
    inner
        .child_by_field_name("arguments")
        .and_then(first_non_comment_child)
        .unwrap_or(node)
}

fn binary_composite_children<'tree>(parsed: &ParsedFile, inner: Node<'tree>) -> Vec<Node<'tree>> {
    let operator = parsed
        .text_of(inner.child_by_field_name("operator"))
        .unwrap_or_default();
    if !FALLBACK_OPERATORS.contains(&operator) && operator != "&&" {
        return Vec::new();
    }
    let mut children: Vec<Node<'_>> = inner.child_by_field_name("right").into_iter().collect();
    if FALLBACK_OPERATORS.contains(&operator) {
        children.extend(inner.child_by_field_name("left"));
    }
    children
}

pub(crate) fn script_composite_children<'tree>(parsed: &ParsedFile, inner: Node<'tree>) -> Vec<Node<'tree>> {
    match inner.kind() {
        "object" => spread_children(inner, "spread_element", first_non_comment_child),
        "assignment_expression" => inner.child_by_field_name("right").into_iter().collect(),
        "call_expression" => call_composite_children(parsed, inner),
        "binary_expression" => binary_composite_children(parsed, inner),
        "ternary_expression" => [
            inner.child_by_field_name("consequence"),
            inner.child_by_field_name("alternative"),
        ]
        .into_iter()
        .flatten()
        .collect(),
        _ => Vec::new(),
    }
}

pub(crate) fn is_env_value_expr(
    parsed: &ParsedFile,
    node: Option<Node<'_>>,
    bindings: &Bindings,
    scopes: &mut ScriptScopes,
    active: &NameSet,
    proc_vars: &NameSet,
) -> bool {
    let Some(inner) = unwrap_script_expr(node) else {
        return false;
    };
    real_process_env(parsed, Some(inner), bindings, scopes, proc_vars)
        || (matches!(inner.kind(), "identifier" | "shorthand_property_identifier")
            && active.contains(parsed.node_text(inner)))
        || script_composite_children(parsed, inner)
            .into_iter()
            .any(|child| is_env_value_expr(parsed, Some(child), bindings, scopes, active, proc_vars))
}

pub(crate) fn env_expr_level(
    parsed: &ParsedFile,
    value: Option<Node<'_>>,
    bindings: &Bindings,
    scopes: &mut ScriptScopes,
    active: &NameSet,
    proven: &NameSet,
    proc_vars: &NameSet,
) -> i32 {
    if is_env_value_expr(parsed, value, bindings, scopes, proven, proc_vars) {
        ENV_PROVEN
    } else if is_env_value_expr(parsed, value, bindings, scopes, active, proc_vars) {
        ENV_INFERRED
    } else {
        ENV_NONE
    }
}

fn assign_target<'tree>(items: &[Node<'tree>]) -> Option<Node<'tree>> {
    let mut target = unwrap_script_expr(Some(items[0]));
    if let Some(inner) = target.filter(|target| SCRIPT_ASSIGN_KINDS.contains(&target.kind())) {
        target = unwrap_script_expr(inner.child_by_field_name("left"));
    }
    target.filter(|target| target.kind() == "identifier")
}

fn source_nodes<'tree>(items: &[Node<'tree>]) -> Vec<Node<'tree>> {
    items[1..]
        .iter()
        .filter_map(|source| {
            (source.kind() != "spread_element")
                .then_some(*source)
                .or_else(|| first_non_comment_child(*source))
        })
        .collect()
}

pub(crate) fn object_assign_target_and_sources<'tree>(
    parsed: &ParsedFile,
    call: Node<'tree>,
) -> Option<(String, Vec<Node<'tree>>)> {
    if normalized_callee(parsed, call.child_by_field_name("function")) != "Object.assign" {
        return None;
    }
    let items = non_comment_children(call.child_by_field_name("arguments")?);
    if items.len() < OBJECT_ASSIGN_MIN_ARGS {
        return None;
    }
    let target = assign_target(&items)?;
    let sources = source_nodes(&items);
    (!sources.is_empty()).then(|| (parsed.node_text(target).to_string(), sources))
}
