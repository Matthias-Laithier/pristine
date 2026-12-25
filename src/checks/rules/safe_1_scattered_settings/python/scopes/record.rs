use super::super::flow_sources::splat_children;
use super::super::syntax::bound_identifiers;
use super::super::types::{BODY_EVENT_KINDS, ENV_NONE, STOP_SCOPES};
use super::clears::{record_non_assignment, record_py_clear, record_py_clears};
use super::context::{PyBodyContext, record_py_env_level};
use super::eval::eval_rhs_in_scope;
use crate::checks::boundaries::data_flow::common::{py_non_comment_children, unwrap_parens};
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::parsing::owned_nodes;
use crate::syntax::python_calls::positional_arguments;
use crate::syntax::{Language, ParsedFile};
use tree_sitter::Node;

fn py_event_order(node: Node<'_>) -> (i64, i64) {
    match node.kind() {
        "assignment" | "augmented_assignment" | "named_expression" | "call" => {
            (node.end_byte() as i64, -(node.start_byte() as i64))
        }
        "for_statement" | "with_statement" => {
            let body = child_by_field_id(node, field_ids(Language::Python).body);
            let start = body.map_or(node.start_byte(), |body| body.start_byte());
            (start as i64, -(node.end_byte() as i64))
        }
        _ => (node.start_byte() as i64, -(node.end_byte() as i64)),
    }
}
fn assignment_target_and_rhs<'tree>(
    parsed: &ParsedFile,
    node: Node<'tree>,
) -> (Option<Node<'tree>>, Option<Node<'tree>>, bool) {
    let fields = field_ids(Language::Python);
    let is_aug = node.kind() == "augmented_assignment";
    if is_aug && parsed.text_of(child_by_field_id(node, fields.operator)) != Some("|=") {
        return (None, None, is_aug);
    }
    let (left_field, right_field) = if node.kind() == "named_expression" {
        (fields.name, fields.value)
    } else {
        (fields.left, fields.right)
    };
    (
        child_by_field_id(node, left_field),
        child_by_field_id(node, right_field),
        is_aug,
    )
}
fn update_call_target_and_sources<'tree>(parsed: &ParsedFile, node: Node<'tree>) -> Option<(String, Vec<Node<'tree>>)> {
    let fields = field_ids(Language::Python);
    let function = unwrap_parens(child_by_field_id(node, fields.function))?;
    if function.kind() != "attribute" || parsed.text_of(child_by_field_id(function, fields.attribute)) != Some("update")
    {
        return None;
    }
    let object = unwrap_parens(child_by_field_id(function, fields.object))?;
    let arguments = child_by_field_id(node, fields.arguments)?;
    if object.kind() != "identifier" {
        return None;
    }
    let positional: Vec<Node<'tree>> = positional_arguments(&py_non_comment_children(arguments))
        .into_iter()
        .filter(|argument| argument.kind() != "dictionary_splat")
        .collect();
    let mut sources = positional;
    sources.extend(splat_children(arguments));
    (!sources.is_empty()).then(|| (parsed.node_text(object).to_string(), sources))
}
fn record_py_update_call(ctx: &mut PyBodyContext<'_, '_>, node: Node<'_>) {
    let Some((name, sources)) = update_call_target_and_sources(ctx.parsed, node) else {
        return;
    };
    let level = sources
        .into_iter()
        .map(|source| eval_rhs_in_scope(ctx, node, source))
        .max()
        .unwrap_or_default();
    if level > ENV_NONE {
        record_py_env_level(ctx, node, &name, level);
    }
}
fn record_identifier_assignment(
    ctx: &mut PyBodyContext<'_, '_>,
    node: Node<'_>,
    left: Node<'_>,
    right: Option<Node<'_>>,
    is_aug: bool,
) {
    let name = ctx.parsed.node_text(left).to_string();
    if name.is_empty() {
        return;
    }
    let Some(right) = right else {
        ctx.mark_local(&name);
        return;
    };
    let level = eval_rhs_in_scope(ctx, node, right);
    if is_aug && level == ENV_NONE {
        return;
    }
    ctx.mark_local(&name);
    if level == ENV_NONE {
        record_py_clear(ctx, node, &name, node.end_byte(), true);
        return;
    }
    record_py_env_level(ctx, node, &name, level);
}
fn record_py_assignment(ctx: &mut PyBodyContext<'_, '_>, node: Node<'_>) {
    let (left, right, is_aug) = assignment_target_and_rhs(ctx.parsed, node);
    let Some(left) = left else {
        return;
    };
    if left.kind() != "identifier" {
        if !is_aug {
            let names = bound_identifiers(ctx.parsed, Some(left));
            record_py_clears(ctx, node, &names, node.end_byte(), true);
        }
        return;
    }
    record_identifier_assignment(ctx, node, left, right, is_aug);
}
pub(crate) fn record_body_assignments(ctx: &mut PyBodyContext<'_, '_>, has_update: bool) {
    let mut nodes = owned_nodes(ctx.body, STOP_SCOPES);
    nodes.retain(|node| {
        let kind = node.kind();
        (has_update || kind != "call") && BODY_EVENT_KINDS.contains(&kind)
    });
    nodes.sort_by_key(|node| py_event_order(*node));
    for node in nodes {
        match node.kind() {
            "assignment" | "augmented_assignment" | "named_expression" => record_py_assignment(ctx, node),
            "call" => record_py_update_call(ctx, node),
            _ => record_non_assignment(ctx, node),
        }
    }
}
