use std::collections::HashMap;

use tree_sitter::Node;

use crate::syntax::parsing::{subtree_nodes, typed_subtree_nodes};
use crate::syntax::{ParsedFile, named_children, node_text};

use super::{FUNCTION_KIND, SPLATS};

pub(super) fn first_identifier<'a>(group: Node<'a>) -> Option<Node<'a>> {
    if group.kind() == "identifier" {
        return Some(group);
    }
    if let Some(first) = group.named_child(0).filter(|first| first.kind() == "identifier") {
        return Some(first);
    }
    subtree_nodes(group)
        .into_iter()
        .find(|node| node.kind() == "identifier")
}

pub fn parameter_groups<'a>(text: &str, function: Node<'a>) -> Vec<(String, Node<'a>)> {
    let declared = function
        .child_by_field_name("parameters")
        .filter(|_| function.kind() == FUNCTION_KIND);
    let Some(declared) = declared else {
        return Vec::new();
    };
    named_children(declared)
        .into_iter()
        .filter_map(|group| {
            let name = first_identifier(group)?;
            Some((node_text(text, name).to_string(), group))
        })
        .collect()
}

pub fn parameters<'a>(text: &str, function: Node<'a>) -> HashMap<String, Node<'a>> {
    parameter_groups(text, function).into_iter().collect()
}

pub fn is_variadic(parameter: Node<'_>) -> bool {
    SPLATS.contains(&parameter.kind())
        || named_children(parameter)
            .iter()
            .any(|child| SPLATS.contains(&child.kind()))
}

pub fn named_parameter_groups<'a>(text: &str, function: Node<'a>) -> Vec<(String, Node<'a>)> {
    parameter_groups(text, function)
        .into_iter()
        .filter(|(_, group)| !is_variadic(*group))
        .collect()
}

pub fn named_parameters<'a>(text: &str, function: Node<'a>) -> HashMap<String, Node<'a>> {
    named_parameter_groups(text, function).into_iter().collect()
}

pub fn parameter_names(text: &str, function: Node<'_>) -> Vec<String> {
    named_parameter_groups(text, function)
        .into_iter()
        .map(|(name, _)| name)
        .collect()
}

pub fn all_parameter_names(source: &ParsedFile) -> Vec<String> {
    source
        .nodes_of(&[FUNCTION_KIND])
        .into_iter()
        .flat_map(|node| parameter_names(&source.text, node))
        .collect()
}

pub fn all_parameter_names_in(text: &str, source: Node<'_>) -> Vec<String> {
    typed_subtree_nodes(source, &[FUNCTION_KIND])
        .into_iter()
        .flat_map(|node| parameter_names(text, node))
        .collect()
}
