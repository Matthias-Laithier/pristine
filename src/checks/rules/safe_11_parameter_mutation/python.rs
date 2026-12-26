use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::python_bindings::{MUTABLE_TYPES, bound_names, type_name};
use super::{Facts, Params};
use crate::syntax::python_scopes::{named_parameters, own_nodes};
use crate::syntax::{NESTED_SCOPE_KINDS, ParsedFile, named_children};

const IN_PLACE_METHODS: &[&str] = &[
    "append",
    "extend",
    "insert",
    "pop",
    "remove",
    "clear",
    "update",
    "setdefault",
    "add",
    "discard",
    "sort",
    "reverse",
];
const SCAN_KINDS: &[&str] = &["assignment", "augmented_assignment", "delete_statement", "call"];
const BINDING_KINDS: &[&str] = &[
    "global_statement",
    "nonlocal_statement",
    "assignment",
    "augmented_assignment",
    "for_statement",
    "for_in_clause",
    "named_expression",
    "as_pattern",
];

pub(super) const FACTS: Facts = Facts {
    python: true,
    candidate,
    functions,
    parameters,
    mutation,
    rebound,
    shadowed: None,
    scopes: NESTED_SCOPE_KINDS,
    scan_kinds: SCAN_KINDS,
};

fn candidate(parsed: &ParsedFile) -> bool {
    parsed.text.contains("def ")
        && (parsed.text.contains('[') || IN_PLACE_METHODS.iter().any(|token| parsed.text.contains(token)))
}

fn functions(parsed: &ParsedFile) -> Vec<(Node<'_>, &str)> {
    named_children(parsed.root())
        .into_iter()
        .filter(|node| node.kind() == "function_definition")
        .filter_map(|node| {
            let name = parsed.text_of(node.child_by_field_name("name")).unwrap_or("");
            (!name.starts_with("test_") && !name.starts_with('_')).then_some((node, name))
        })
        .collect()
}

fn mutable_annotation(parsed: &ParsedFile, group: &Node<'_>) -> bool {
    group
        .child_by_field_name("type")
        .and_then(|annotation| type_name(parsed, annotation))
        .is_some_and(|name| MUTABLE_TYPES.contains(&name))
}

fn parameters(parsed: &ParsedFile, function: Node<'_>, _shadowed: &FxHashSet<&str>) -> Params {
    let declared: Vec<(String, Node<'_>)> = named_parameters(&parsed.text, function)
        .into_iter()
        .filter(|(name, _)| !matches!(name.as_str(), "self" | "cls"))
        .collect();
    let collections = declared
        .iter()
        .filter(|(_, group)| mutable_annotation(parsed, group))
        .map(|(name, _)| name.clone())
        .collect();
    Params {
        declared: declared.into_iter().map(|(name, _)| name).collect(),
        collections,
        typed: Default::default(),
    }
}

fn mutation<'a>(parsed: &'a ParsedFile, node: Node<'_>, params: &Params) -> Option<&'a str> {
    if node.kind() != "call" {
        let name = write_targets(node)
            .into_iter()
            .find_map(|target| subscript_root(parsed, target))?;
        return params.declared.contains(name).then_some(name);
    }
    let callee = node
        .child_by_field_name("function")
        .filter(|node| node.kind() == "attribute")?;
    let receiver = callee
        .child_by_field_name("object")
        .filter(|node| node.kind() == "identifier")?;
    let attribute = parsed.text_of(callee.child_by_field_name("attribute"))?;
    let name = parsed.node_text(receiver);
    let in_place = IN_PLACE_METHODS.contains(&attribute);
    (in_place && params.collections.contains(name)).then_some(name)
}

fn rebound<'a>(parsed: &'a ParsedFile, definition: Node<'a>) -> FxHashSet<String> {
    own_nodes(definition, NESTED_SCOPE_KINDS, Some(BINDING_KINDS))
        .into_iter()
        .flat_map(|node| bound_names(parsed, node))
        .map(str::to_string)
        .collect()
}

pub(super) fn callback_names(parsed: &ParsedFile) -> FxHashSet<&str> {
    parsed
        .nodes_of(&["identifier"])
        .into_iter()
        .filter(|name| {
            name.parent().is_some_and(|holder| {
                holder.kind() != "function_definition"
                    && !(holder.kind() == "call" && holder.child_by_field_name("function") == Some(*name))
            })
        })
        .map(|name| parsed.node_text(name))
        .collect()
}

fn write_targets(node: Node<'_>) -> Vec<Node<'_>> {
    let target = match node.kind() {
        "assignment" | "augmented_assignment" => node.child_by_field_name("left"),
        "delete_statement" => named_children(node).first().copied(),
        _ => None,
    };
    target.map_or_else(Vec::new, |target| {
        std::iter::once(target).chain(named_children(target)).collect()
    })
}

fn subscript_root<'a>(parsed: &'a ParsedFile, target: Node<'_>) -> Option<&'a str> {
    let mut holder = target;
    while holder.kind() == "subscript" && parsed.child_nodes_by_field(holder, "subscript").len() == 1 {
        holder = holder.child_by_field_name("value").unwrap_or(holder);
        if holder.kind() == "identifier" {
            return Some(parsed.node_text(holder));
        }
    }
    None
}
