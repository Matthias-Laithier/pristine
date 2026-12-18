use std::collections::HashMap;

use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::checks::boundaries::data_flow::common::{first_named_child, unwrap_nodes};
use crate::syntax::calls::callee_of;
use crate::syntax::python_calls::qualified_callee;
use crate::syntax::{ParsedFile, named_children};

const MODEL_FACTORIES: &[&str] = &["model_validate", "model_validate_json", "model_construct"];

pub(super) fn unwrap_type(node: Option<Node<'_>>) -> Option<Node<'_>> {
    unwrap_nodes(node, &["type", "parenthesized_expression"], first_named_child, true)
}

fn tail_name(parsed: &ParsedFile, node: Option<Node<'_>>) -> String {
    let text = parsed.text_of(node).unwrap_or("");
    text.rsplit('.').next().unwrap_or("").to_string()
}

fn generic_type_parts<'a>(parsed: &ParsedFile, node: Node<'a>) -> (String, Vec<Node<'a>>) {
    let children = named_children(node);
    (
        tail_name(parsed, children.first().copied()),
        named_children(children[1]),
    )
}

fn subscript_parts<'a>(parsed: &'a ParsedFile, node: Node<'a>) -> (String, Vec<Node<'a>>) {
    let Some(base) = node.child_by_field_name("value") else {
        return (String::new(), Vec::new());
    };
    let raw_args = parsed.child_nodes_by_field(node, "subscript");
    let args = if raw_args.len() == 1 && raw_args[0].kind() == "tuple" {
        named_children(raw_args[0])
    } else {
        raw_args
    };
    (tail_name(parsed, Some(base)), args)
}

pub(super) fn generic_parts<'a>(parsed: &'a ParsedFile, node: Node<'a>) -> (String, Vec<Node<'a>>) {
    match node.kind() {
        "generic_type" if node.named_child_count() > 1 => generic_type_parts(parsed, node),
        "subscript" => subscript_parts(parsed, node),
        _ => (String::new(), Vec::new()),
    }
}

pub(super) fn annotation_model_name(
    parsed: &ParsedFile,
    type_node: Option<Node<'_>>,
    model_names: &FxHashSet<String>,
) -> Option<String> {
    let inner = unwrap_type(type_node)?;
    if inner.kind() == "identifier" {
        let name = parsed.text_of(Some(inner)).unwrap_or("");
        return model_names.contains(name).then(|| name.to_string());
    }
    if matches!(inner.kind(), "union_type" | "binary_operator") {
        return named_children(inner)
            .into_iter()
            .find_map(|child| annotation_model_name(parsed, Some(child), model_names));
    }
    let (base, args) = generic_parts(parsed, inner);
    if matches!(base.as_str(), "Optional" | "Annotated") {
        return annotation_model_name(parsed, args.first().copied(), model_names);
    }
    None
}

pub(super) fn is_optional_type(parsed: &ParsedFile, type_node: Option<Node<'_>>) -> bool {
    let Some(inner) = unwrap_type(type_node) else {
        return true;
    };
    match inner.kind() {
        "none" => true,
        "identifier" | "attribute" => {
            let name = parsed.text_of(Some(inner)).unwrap_or("");
            matches!(name.rsplit('.').next().unwrap_or(""), "Any" | "object" | "None")
        }
        "union_type" | "binary_operator" => named_children(inner)
            .into_iter()
            .any(|child| is_optional_type(parsed, Some(child))),
        _ => optional_generic(parsed, inner),
    }
}

fn optional_generic(parsed: &ParsedFile, inner: Node<'_>) -> bool {
    let (base, args) = generic_parts(parsed, inner);
    match base.as_str() {
        "Optional" => true,
        "Union" => args.into_iter().any(|arg| is_optional_type(parsed, Some(arg))),
        "Annotated" => args.first().is_some_and(|arg| is_optional_type(parsed, Some(*arg))),
        _ => false,
    }
}

pub(super) fn is_model_construction(
    parsed: &ParsedFile,
    node: Option<Node<'_>>,
    model_names: &FxHashSet<String>,
) -> bool {
    let Some(node) = node.filter(|node| node.kind() == "call") else {
        return false;
    };
    let callee = callee_of(&parsed.text, node);
    if model_names.contains(callee.as_ref()) {
        return true;
    }
    match callee.rsplit_once('.') {
        Some((receiver, method)) => model_names.contains(receiver) && MODEL_FACTORIES.contains(&method),
        None => false,
    }
}

pub(super) fn parameter_name<'a>(parsed: &'a ParsedFile, param: Node<'_>) -> Option<&'a str> {
    let mut node = param.child_by_field_name("name");
    if node.is_none() && param.kind() == "typed_parameter" {
        node = named_children(param)
            .into_iter()
            .find(|child| child.kind() == "identifier");
    }
    parsed.text_of(node)
}

pub(super) fn qualified_or_raw(callee: &str, bindings: &HashMap<String, String>) -> String {
    qualified_callee(callee, bindings).unwrap_or_else(|| callee.to_string())
}
