use tree_sitter::Node;

use crate::syntax::fields::{FieldIds, child_by_field_id, field_ids, field_ids_for_node};
use crate::syntax::kinds::kind_name_for_node;
use crate::syntax::{COMMENT_KINDS, CommentText, DOCUMENTATION_PREFIXES, FunctionSpan, Language, line_of, node_text};

pub const HOC_WRAPPERS: &[&str] = &["memo", "React.memo", "forwardRef", "React.forwardRef"];
const ANONYMOUS_NAME: &str = "<anonymous>";

#[inline]
fn name_child_with_fields<'a>(node: Node<'a>, ids: Option<&FieldIds>) -> Option<Node<'a>> {
    ids.map_or_else(
        || node.child_by_field_name("name"),
        |fields| child_by_field_id(node, fields.name),
    )
}

fn function_name_with_fields<'a>(text: &'a str, node: Node<'_>, ids: Option<&FieldIds>) -> &'a str {
    name_child_with_fields(node, ids)
        .map(|found| node_text(text, found))
        .filter(|name| !name.is_empty())
        .or_else(|| {
            node.parent()
                .and_then(|parent| name_child_with_fields(parent, ids))
                .map(|found| node_text(text, found))
                .filter(|name| !name.is_empty())
        })
        .unwrap_or(ANONYMOUS_NAME)
}

pub fn function_name<'a>(text: &'a str, node: Node<'_>) -> &'a str {
    function_name_with_fields(text, node, field_ids_for_node(node))
}

pub(crate) fn function_name_for_language<'a>(text: &'a str, node: Node<'_>, language: Language) -> &'a str {
    function_name_with_fields(text, node, Some(field_ids(language)))
}

fn hoc_call_parent_with_fields<'a>(text: &str, holder: Node<'a>, ids: Option<&FieldIds>) -> Option<Node<'a>> {
    if kind_name_for_node(holder) != "arguments" {
        return None;
    }
    let call = holder
        .parent()
        .filter(|call| kind_name_for_node(*call) == "call_expression")?;
    let function = ids.map_or_else(
        || call.child_by_field_name("function"),
        |fields| child_by_field_id(call, fields.function),
    )?;
    HOC_WRAPPERS
        .contains(&node_text(text, function))
        .then(|| call.parent())
        .flatten()
}

fn outer_holder_with_fields<'a>(text: &str, node: Node<'a>, ids: Option<&FieldIds>) -> Option<Node<'a>> {
    let mut holder = node.parent();
    while let Some(current) = holder {
        let wrapped = if kind_name_for_node(current) == "parenthesized_expression" {
            current.parent()
        } else {
            hoc_call_parent_with_fields(text, current, ids)
        };
        let Some(parent) = wrapped else {
            break;
        };
        holder = Some(parent);
    }
    holder
}

fn script_function_name_with_fields<'a>(text: &'a str, node: Node<'_>, ids: Option<&FieldIds>) -> Option<&'a str> {
    if matches!(kind_name_for_node(node), "function_declaration" | "function_expression")
        && let Some(declared) = name_child_with_fields(node, ids)
    {
        return Some(node_text(text, declared));
    }
    let target = outer_holder_with_fields(text, node, ids)
        .filter(|current| kind_name_for_node(*current) == "variable_declarator")
        .and_then(|declarator| name_child_with_fields(declarator, ids))?;
    (kind_name_for_node(target) == "identifier").then(|| node_text(text, target))
}

pub fn script_function_name<'a>(text: &'a str, node: Node<'_>) -> Option<&'a str> {
    script_function_name_with_fields(text, node, field_ids_for_node(node))
}

pub(crate) fn script_function_name_for_language<'a>(
    text: &'a str,
    node: Node<'_>,
    language: Language,
) -> Option<&'a str> {
    script_function_name_with_fields(text, node, Some(field_ids(language)))
}

pub fn function_span(text: &str, node: Node<'_>) -> FunctionSpan {
    FunctionSpan {
        name: function_name(text, node).to_string(),
        start_line: line_of(node),
        end_line: node.end_position().row + 1,
    }
}

pub(crate) fn function_span_for_language(text: &str, node: Node<'_>, language: Language) -> FunctionSpan {
    FunctionSpan {
        name: function_name_for_language(text, node, language).to_string(),
        start_line: line_of(node),
        end_line: node.end_position().row + 1,
    }
}

pub fn comment_text(text: &str, node: Node<'_>) -> CommentText {
    let value = node_text(text, node);
    let is_documentation = !COMMENT_KINDS.contains(&kind_name_for_node(node))
        || DOCUMENTATION_PREFIXES
            .iter()
            .any(|prefix| value.trim_start().starts_with(prefix));
    CommentText {
        line: line_of(node),
        text: value.to_string(),
        is_documentation,
    }
}
