use tree_sitter::Node;

use crate::syntax::fields::{child_by_field_id, field_ids_for_node};
use crate::syntax::{COMMENT_KINDS, CommentText, DOCUMENTATION_PREFIXES, FunctionSpan, line_of, node_text};

pub const HOC_WRAPPERS: &[&str] = &["memo", "React.memo", "forwardRef", "React.forwardRef"];
const ANONYMOUS_NAME: &str = "<anonymous>";

fn name_child(node: Node<'_>) -> Option<Node<'_>> {
    field_ids_for_node(node).map_or_else(
        || node.child_by_field_name("name"),
        |ids| child_by_field_id(node, ids.name),
    )
}

pub fn function_name<'a>(text: &'a str, node: Node<'_>) -> &'a str {
    name_child(node)
        .map(|found| node_text(text, found))
        .filter(|name| !name.is_empty())
        .or_else(|| {
            node.parent()
                .and_then(name_child)
                .map(|found| node_text(text, found))
                .filter(|name| !name.is_empty())
        })
        .unwrap_or(ANONYMOUS_NAME)
}

fn hoc_call_parent<'a>(text: &str, holder: Node<'a>) -> Option<Node<'a>> {
    if holder.kind() != "arguments" {
        return None;
    }
    let call = holder.parent().filter(|call| call.kind() == "call_expression")?;
    let function = field_ids_for_node(call).map_or_else(
        || call.child_by_field_name("function"),
        |ids| child_by_field_id(call, ids.function),
    )?;
    HOC_WRAPPERS
        .contains(&node_text(text, function))
        .then(|| call.parent())
        .flatten()
}

fn outer_holder<'a>(text: &str, node: Node<'a>) -> Option<Node<'a>> {
    let mut holder = node.parent();
    while let Some(current) = holder {
        let wrapped = if current.kind() == "parenthesized_expression" {
            current.parent()
        } else {
            hoc_call_parent(text, current)
        };
        let Some(parent) = wrapped else {
            break;
        };
        holder = Some(parent);
    }
    holder
}

pub fn script_function_name<'a>(text: &'a str, node: Node<'_>) -> Option<&'a str> {
    if matches!(node.kind(), "function_declaration" | "function_expression")
        && let Some(declared) = name_child(node)
    {
        return Some(node_text(text, declared));
    }
    let target = outer_holder(text, node)
        .filter(|current| current.kind() == "variable_declarator")
        .and_then(name_child)?;
    (target.kind() == "identifier").then(|| node_text(text, target))
}

pub fn function_span(text: &str, node: Node<'_>) -> FunctionSpan {
    FunctionSpan {
        name: function_name(text, node).to_string(),
        start_line: line_of(node),
        end_line: node.end_position().row + 1,
    }
}

pub fn comment_text(text: &str, node: Node<'_>) -> CommentText {
    let value = node_text(text, node);
    let is_documentation = !COMMENT_KINDS.contains(&node.kind())
        || DOCUMENTATION_PREFIXES
            .iter()
            .any(|prefix| value.trim_start().starts_with(prefix));
    CommentText {
        line: line_of(node),
        text: value.to_string(),
        is_documentation,
    }
}
