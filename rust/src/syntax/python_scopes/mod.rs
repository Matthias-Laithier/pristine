use tree_sitter::Node;

use crate::syntax::{NESTED_SCOPE_KINDS, ParsedFile, named_children, node_text};

mod parameters;

pub use parameters::{
    all_parameter_names, all_parameter_names_in, is_variadic, named_parameter_groups, named_parameters,
    parameter_groups, parameter_names, parameters,
};

use parameters::first_identifier;

pub const FUNCTION_KIND: &str = "function_definition";
pub const CLASS_KIND: &str = "class_definition";
pub const DECORATED_KIND: &str = "decorated_definition";
pub const ASSIGNMENT_KIND: &str = "assignment";
pub const RETURN_KIND: &str = "return_statement";
pub const SPLATS: &[&str] = &["list_splat_pattern", "dictionary_splat_pattern"];

pub fn module_root<'a>(node: Node<'a>) -> Node<'a> {
    std::iter::successors(Some(node), |current| current.parent())
        .last()
        .unwrap_or(node)
}

pub fn ancestors<'a>(node: Node<'a>) -> Vec<Node<'a>> {
    std::iter::successors(node.parent(), |current| current.parent()).collect()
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

fn matches_kind(kinds: Option<&[&str]>, kind: &str) -> bool {
    kinds.is_none_or(|accepted| accepted.contains(&kind))
}

pub fn own_nodes<'a>(scope: Node<'a>, boundaries: &[&str], kinds: Option<&[&str]>) -> Vec<Node<'a>> {
    let mut pending = named_children(scope);
    pending.reverse();
    let mut output = Vec::new();
    while let Some(node) = pending.pop() {
        let kind = node.kind();
        if matches_kind(kinds, kind) {
            output.push(node);
        }
        if boundaries.contains(&kind) {
            continue;
        }
        pending.extend(named_children(node).into_iter().rev());
    }
    output
}

pub fn own_scope_nodes<'a>(scope: Node<'a>) -> Vec<Node<'a>> {
    own_nodes(scope, NESTED_SCOPE_KINDS, None)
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
    named_children(declared)
        .into_iter()
        .filter(|group| !is_variadic(*group))
        .find_map(first_identifier)
        .map(|name| node_text(text, name))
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
        .map(|node| node.named_child(0))
        .collect()
}

impl ParsedFile {
    pub fn all_parameter_names(&self) -> Vec<String> {
        all_parameter_names(self)
    }
}
