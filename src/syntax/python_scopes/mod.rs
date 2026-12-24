use tree_sitter::Node;

use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::splat::{KindSet, next_bounded};
use crate::syntax::{Language, NESTED_SCOPE_KINDS, ParsedFile, named_children, node_text};

mod parameters;

pub use parameters::{
    all_parameter_names, all_parameter_names_in, all_parameter_names_ref, is_variadic, named_parameter_groups,
    named_parameters, parameter_groups, parameter_names, parameters,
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
        if NESTED_SCOPE_KINDS.contains(&current.kind()) {
            return current;
        }
        let Some(parent) = current.parent() else {
            return current;
        };
        ancestor = Some(parent);
    }
    node
}

fn accepts_kind(accepted: Option<&KindSet>, id: u16) -> bool {
    accepted.is_none_or(|set| set.contains(id))
}

pub fn own_nodes<'a>(scope: Node<'a>, boundaries: &[&str], kinds: Option<&[&str]>) -> Vec<Node<'a>> {
    let mut output = Vec::new();
    let mut cursor = scope.walk();
    if !cursor.goto_first_child() {
        return output;
    }
    let language = scope.language();
    let accepted = kinds.map(|list| KindSet::from_kinds(&language, list));
    if accepted.as_ref().is_some_and(KindSet::is_empty) {
        return output;
    }
    let stops = KindSet::from_kinds(&language, boundaries);
    let mut depth = 1usize;
    loop {
        let node = cursor.node();
        let named = node.is_named();
        let id = node.kind_id();
        if named && accepts_kind(accepted.as_ref(), id) {
            output.push(node);
        }
        if named && !stops.contains(id) && cursor.goto_first_child() {
            depth += 1;
            continue;
        }
        if !next_bounded(&mut cursor, &mut depth, 1) {
            return output;
        }
    }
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
    let declared = child_by_field_id(function, field_ids(Language::Python).parameters)?;
    named_children(declared)
        .into_iter()
        .filter(|group| !is_variadic(*group))
        .find_map(first_identifier)
        .map(|name| node_text(text, name))
}

pub fn assigned_values<'a>(text: &str, scope: Node<'a>, target: &str) -> Vec<Node<'a>> {
    let fields = field_ids(Language::Python);
    own_nodes(scope, NESTED_SCOPE_KINDS, Some(&[ASSIGNMENT_KIND]))
        .into_iter()
        .filter_map(|node| {
            let left = child_by_field_id(node, fields.left)?;
            let value = child_by_field_id(node, fields.right)?;
            (node_text(text, left) == target).then_some(value)
        })
        .collect()
}

pub fn defined_function<'a>(text: &str, scope: Node<'a>, name: Option<&str>) -> Option<Node<'a>> {
    let name_field = field_ids(Language::Python).name;
    own_nodes(scope, NESTED_SCOPE_KINDS, Some(&[FUNCTION_KIND]))
        .into_iter()
        .find(|node| child_by_field_id(*node, name_field).map(|found| node_text(text, found)) == name)
}

pub fn returned_values<'a>(definition: Node<'a>) -> Vec<Option<Node<'a>>> {
    own_nodes(definition, NESTED_SCOPE_KINDS, Some(&[RETURN_KIND]))
        .into_iter()
        .map(|node| node.named_child(0))
        .collect()
}

impl ParsedFile {
    pub fn all_parameter_names(&self) -> Vec<String> {
        all_parameter_names(self)
    }

    pub fn all_parameter_names_ref(&self) -> &[String] {
        all_parameter_names_ref(self)
    }
}
