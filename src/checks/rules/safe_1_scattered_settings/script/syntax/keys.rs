use super::super::model::Bindings;
use super::unwrap_script_expr;
use super::writes::{is_in_type_query, is_method_callee, is_script_write};
use crate::checks::boundaries::data_flow::common::script_string_literal;
use crate::syntax::{ParsedFile, node_text};
use tree_sitter::Node;

fn subscript_key_name(
    parsed: &ParsedFile,
    key: Option<Node<'_>>,
    constants: Option<&Bindings>,
    is_shadowed_key: bool,
) -> Option<String> {
    let unwrapped = key.and_then(|key| unwrap_script_expr(Some(key)));
    if let Some(name) = script_string_literal(parsed, unwrapped) {
        return Some(name);
    }
    if is_shadowed_key {
        return None;
    }
    let identifier = unwrapped.filter(|node| node.kind() == "identifier")?;
    constants?.get(parsed.node_text(identifier)).cloned()
}

pub(crate) fn member_or_subscript_key<'tree>(
    parsed: &ParsedFile,
    node: Node<'tree>,
    constants: Option<&Bindings>,
    is_shadowed_key: bool,
) -> Option<(Node<'tree>, String)> {
    if is_script_write(node) || is_method_callee(node) || is_in_type_query(node) {
        return None;
    }
    let object = unwrap_script_expr(node.child_by_field_name("object"))?;
    let key = node
        .child_by_field_name("property")
        .or_else(|| node.child_by_field_name("index"));
    let name = if node.kind() == "member_expression" {
        key.map(|key| node_text(&parsed.text, key))
            .unwrap_or_default()
            .to_string()
    } else {
        subscript_key_name(parsed, key, constants, is_shadowed_key)?
    };
    Some((object, name))
}
