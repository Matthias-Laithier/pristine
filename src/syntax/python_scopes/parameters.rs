use std::collections::HashMap;

use tree_sitter::Node;

use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::kinds::{kind_id_for, kind_name};
use crate::syntax::parsing::typed_subtree_nodes;
use crate::syntax::splat::next_sibling_or_up;
use crate::syntax::{Language, ParsedFile, node_text};

use super::{FUNCTION_KIND, SPLATS};

pub(super) fn first_identifier<'a>(group: Node<'a>) -> Option<Node<'a>> {
    let ident_id = kind_id_for(Language::Python, "identifier");
    if group.kind_id() == ident_id {
        return Some(group);
    }
    if let Some(first) = group.named_child(0).filter(|first| first.kind_id() == ident_id) {
        return Some(first);
    }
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
    if kind_name(Language::Python, function.kind_id()) != FUNCTION_KIND {
        return Vec::new();
    }
    let Some(declared) = child_by_field_id(function, field_ids(Language::Python).parameters) else {
        return Vec::new();
    };
    let count = declared.named_child_count();
    if count == 0 {
        return Vec::new();
    }
    let mut cursor = declared.walk();
    if !cursor.goto_first_child() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(count);
    loop {
        let group = cursor.node();
        if group.is_named()
            && let Some(name) = first_identifier(group)
        {
            out.push((node_text(text, name).to_string(), group));
        }
        if !cursor.goto_next_sibling() {
            return out;
        }
    }
}

pub fn parameters<'a>(text: &str, function: Node<'a>) -> HashMap<String, Node<'a>> {
    parameter_groups(text, function).into_iter().collect()
}

pub fn is_variadic(parameter: Node<'_>) -> bool {
    if SPLATS.contains(&kind_name(Language::Python, parameter.kind_id())) {
        return true;
    }
    if parameter.named_child_count() == 0 {
        return false;
    }
    let mut cursor = parameter.walk();
    if !cursor.goto_first_child() {
        return false;
    }
    loop {
        let child = cursor.node();
        if child.is_named() && SPLATS.contains(&kind_name(Language::Python, child.kind_id())) {
            return true;
        }
        if !cursor.goto_next_sibling() {
            return false;
        }
    }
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
        if !source.text.contains("def") {
            return Vec::new();
        }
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
