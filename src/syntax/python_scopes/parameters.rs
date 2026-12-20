use std::collections::HashMap;

use tree_sitter::Node;

use crate::syntax::parsing::typed_subtree_nodes;
use crate::syntax::splat::next_sibling_or_up;
use crate::syntax::{ParsedFile, node_text};

use super::{FUNCTION_KIND, SPLATS};

pub(super) fn first_identifier<'a>(group: Node<'a>) -> Option<Node<'a>> {
    if group.kind() == "identifier" {
        return Some(group);
    }
    if let Some(first) = group.named_child(0).filter(|first| first.kind() == "identifier") {
        return Some(first);
    }
    let ident_id = group.language().id_for_node_kind("identifier", true);
    let mut cursor = group.walk();
    loop {
        let node = cursor.node();
        let named = node.is_named();
        if named && node.kind_id() == ident_id {
            return Some(node);
        }
        if named && cursor.goto_first_child() {
            continue;
        }
        if !next_sibling_or_up(&mut cursor) {
            return None;
        }
    }
}

pub fn parameter_groups<'a>(text: &str, function: Node<'a>) -> Vec<(String, Node<'a>)> {
    let declared = function
        .child_by_field_name("parameters")
        .filter(|_| function.kind() == FUNCTION_KIND);
    let Some(declared) = declared else {
        return Vec::new();
    };
    let mut cursor = declared.walk();
    declared
        .named_children(&mut cursor)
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
    if SPLATS.contains(&parameter.kind()) {
        return true;
    }
    if parameter.named_child_count() == 0 {
        return false;
    }
    let mut cursor = parameter.walk();
    parameter
        .named_children(&mut cursor)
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

pub fn all_parameter_names_ref(source: &ParsedFile) -> &[String] {
    source.python_parameter_names.get_or_init(|| {
        source
            .nodes_of(&[FUNCTION_KIND])
            .into_iter()
            .flat_map(|node| parameter_names(&source.text, node))
            .collect()
    })
}

pub fn all_parameter_names(source: &ParsedFile) -> Vec<String> {
    all_parameter_names_ref(source).to_vec()
}

pub fn all_parameter_names_in(text: &str, source: Node<'_>) -> Vec<String> {
    typed_subtree_nodes(source, &[FUNCTION_KIND])
        .into_iter()
        .flat_map(|node| parameter_names(text, node))
        .collect()
}
