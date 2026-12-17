use std::collections::HashMap;

use tree_sitter::Node;

use super::parsing::{subtree_nodes, typed_subtree_nodes};
use super::{NESTED_SCOPE_KINDS, ParsedFile, named_children, node_text};

pub const FUNCTION_KIND: &str = "function_definition";
pub const CLASS_KIND: &str = "class_definition";
pub const DECORATED_KIND: &str = "decorated_definition";
pub const ASSIGNMENT_KIND: &str = "assignment";
pub const RETURN_KIND: &str = "return_statement";
pub const SPLATS: &[&str] = &["list_splat_pattern", "dictionary_splat_pattern"];

pub fn module_root<'a>(mut node: Node<'a>) -> Node<'a> {
    while let Some(parent) = node.parent() {
        node = parent;
    }
    node
}

pub fn ancestors<'a>(node: Node<'a>) -> Vec<Node<'a>> {
    let mut output = Vec::new();
    let mut ancestor = node.parent();
    while let Some(current) = ancestor {
        output.push(current);
        ancestor = current.parent();
    }
    output
}

pub fn enclosing_functions<'a>(node: Node<'a>) -> Vec<Node<'a>> {
    ancestors(node)
        .into_iter()
        .filter(|ancestor| ancestor.kind() == FUNCTION_KIND)
        .collect()
}

pub fn enclosing_scope<'a>(node: Node<'a>) -> Node<'a> {
    let mut ancestor = node.parent();
    while let Some(current) = ancestor {
        if NESTED_SCOPE_KINDS.contains(&current.kind()) || current.parent().is_none() {
            return current;
        }
        ancestor = current.parent();
    }
    node
}

pub fn own_nodes<'a>(scope: Node<'a>, boundaries: &[&str], kinds: Option<&[&str]>) -> Vec<Node<'a>> {
    let mut pending = named_children(scope);
    pending.reverse();
    let mut output = Vec::new();
    while let Some(node) = pending.pop() {
        let kind = node.kind();
        if kinds.is_none_or(|accepted| accepted.contains(&kind)) {
            output.push(node);
        }
        if boundaries.contains(&kind) {
            continue;
        }
        let mut children = named_children(node);
        children.reverse();
        pending.extend(children);
    }
    output
}

pub fn own_scope_nodes<'a>(scope: Node<'a>) -> Vec<Node<'a>> {
    own_nodes(scope, NESTED_SCOPE_KINDS, None)
}

fn first_identifier<'a>(group: Node<'a>) -> Option<Node<'a>> {
    if group.kind() == "identifier" {
        return Some(group);
    }
    if group.named_child_count() > 0 {
        let first = group.named_child(0)?;
        if first.kind() == "identifier" {
            return Some(first);
        }
    }
    subtree_nodes(group)
        .into_iter()
        .find(|node| node.kind() == "identifier")
}

pub fn parameter_groups<'a>(text: &str, function: Node<'a>) -> Vec<(String, Node<'a>)> {
    let declared = if function.kind() == FUNCTION_KIND {
        function.child_by_field_name("parameters")
    } else {
        None
    };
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

pub fn is_method(function: Node<'_>) -> bool {
    let parent = function.parent();
    let definition = parent.filter(|node| node.kind() == DECORATED_KIND).unwrap_or(function);
    definition
        .parent()
        .is_some_and(|body| body.parent().is_some_and(|owner| owner.kind() == CLASS_KIND))
}

pub fn receiver_name<'a>(text: &'a str, function: Node<'_>) -> Option<&'a str> {
    if function.kind() != FUNCTION_KIND || !is_method(function) {
        return None;
    }
    let declared = function.child_by_field_name("parameters")?;
    for group in named_children(declared) {
        if !is_variadic(group)
            && let Some(name) = first_identifier(group)
        {
            return Some(node_text(text, name));
        }
    }
    None
}

pub fn assigned_values<'a>(text: &str, scope: Node<'a>, target: &str) -> Vec<Node<'a>> {
    own_scope_nodes(scope)
        .into_iter()
        .filter(|node| node.kind() == ASSIGNMENT_KIND)
        .filter_map(|node| {
            let left = node.child_by_field_name("left")?;
            let value = node.child_by_field_name("right")?;
            (node_text(text, left) == target).then_some(value)
        })
        .collect()
}

pub fn defined_function<'a>(text: &str, scope: Node<'a>, name: Option<&str>) -> Option<Node<'a>> {
    own_scope_nodes(scope)
        .into_iter()
        .filter(|node| node.kind() == FUNCTION_KIND)
        .find(|node| node.child_by_field_name("name").map(|found| node_text(text, found)) == name)
}

pub fn returned_values<'a>(definition: Node<'a>) -> Vec<Option<Node<'a>>> {
    own_scope_nodes(definition)
        .into_iter()
        .filter(|node| node.kind() == RETURN_KIND)
        .map(|node| {
            if node.named_child_count() == 0 {
                None
            } else {
                node.named_child(0)
            }
        })
        .collect()
}

impl ParsedFile {
    pub fn all_parameter_names(&self) -> Vec<String> {
        all_parameter_names(self)
    }
}
