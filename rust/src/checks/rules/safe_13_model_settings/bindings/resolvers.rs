use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::clients::script_calls::bound_names;
use crate::syntax::parsing::typed_subtree_nodes;
use crate::syntax::{ParsedFile, named_children};

use super::{BINDING_NODE_KINDS, ModelBindings, unwrapped};

const ASSIGNMENT_KINDS: &[&str] = &[
    "assignment_expression",
    "augmented_assignment_expression",
    "update_expression",
];

pub fn literal_value<'a>(parsed: &ParsedFile, value: Node<'a>, bindings: &ModelBindings<'a>) -> Node<'a> {
    let value = unwrapped(value);
    if !matches!(value.kind(), "identifier" | "shorthand_property_identifier") {
        return value;
    }
    let initial = bindings
        .resolve(value, parsed.node_text(value), false)
        .and_then(|declaration| {
            declaration
                .child_by_field_name("name")
                .filter(|name| name.kind() == "identifier")?;
            declaration.child_by_field_name("value")
        });
    initial.map(unwrapped).unwrap_or(value)
}

pub fn imported_reference(parsed: &ParsedFile, node: Node<'_>, bindings: &ModelBindings<'_>, annotation: bool) -> bool {
    let name = parsed.node_text(node);
    let head = name.split('.').next().unwrap_or("");
    bindings.resolve(node, head, annotation).is_some_and(|declaration| {
        let imports = if annotation {
            &bindings.type_imports
        } else {
            &bindings.runtime_imports
        };
        imports.contains(&declaration.id())
    })
}

fn sdk_annotation(parsed: &ParsedFile, node: Node<'_>, bindings: &ModelBindings<'_>) -> bool {
    if matches!(node.kind(), "type_identifier" | "nested_type_identifier") {
        return imported_reference(parsed, node, bindings, true);
    }
    if !matches!(node.kind(), "type_annotation" | "union_type" | "parenthesized_type") {
        return false;
    }
    named_children(node)
        .into_iter()
        .any(|child| sdk_annotation(parsed, child, bindings))
}

fn declaration_pattern(declaration: Node<'_>) -> Option<Node<'_>> {
    declaration
        .child_by_field_name("name")
        .or_else(|| declaration.child_by_field_name("pattern"))
}

pub fn model_client(parsed: &ParsedFile, call: Node<'_>, bindings: &ModelBindings<'_>) -> bool {
    let Some(function) = call.child_by_field_name("function") else {
        return false;
    };
    if imported_reference(parsed, function, bindings, false) {
        return true;
    }
    let head = parsed.node_text(function).split('.').next().unwrap_or("");
    let Some(declaration) = bindings.resolve(call, head, false) else {
        return false;
    };
    let pattern = declaration_pattern(declaration);
    if !pattern.is_some_and(|pattern| pattern.kind() == "identifier") {
        return false;
    }
    if declaration
        .child_by_field_name("type")
        .is_some_and(|annotation| sdk_annotation(parsed, annotation, bindings))
    {
        return true;
    }
    let Some(value) = declaration.child_by_field_name("value").map(unwrapped) else {
        return false;
    };
    value
        .child_by_field_name("constructor")
        .or_else(|| value.child_by_field_name("function"))
        .is_some_and(|constructor| imported_reference(parsed, constructor, bindings, false))
}

fn assigned_ids(parsed: &ParsedFile, bindings: &ModelBindings<'_>, node: Node<'_>) -> FxHashSet<usize> {
    let target = node
        .child_by_field_name("left")
        .or_else(|| node.child_by_field_name("argument"));
    bound_names(parsed, target)
        .into_iter()
        .filter_map(|name| bindings.resolve(node, &name, false))
        .map(|declaration| declaration.id())
        .collect()
}

pub fn model_bindings(parsed: &ParsedFile) -> ModelBindings<'_> {
    let mut bindings = ModelBindings::default();
    for node in typed_subtree_nodes(parsed.root(), BINDING_NODE_KINDS) {
        if node.kind() == "import_statement" {
            bindings.register_import(parsed, node);
        } else {
            bindings.register_declaration(parsed, node);
        }
    }
    for node in typed_subtree_nodes(parsed.root(), ASSIGNMENT_KINDS) {
        bindings.assigned.extend(assigned_ids(parsed, &bindings, node));
    }
    bindings
}
