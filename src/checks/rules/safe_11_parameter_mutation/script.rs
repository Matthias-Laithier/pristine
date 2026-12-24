use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use super::script_types::{ARRAY_METHODS, MAP_METHODS, SCAN_KINDS, collection_kind, shadowed_collections};
use super::{Facts, Params};
use crate::clients::script_calls::bound_names;
use crate::syntax::parsing::top_level_statements;
use crate::syntax::python_scopes::own_nodes;
use crate::syntax::{ParsedFile, named_children};

const SCRIPT_SCOPES: &[&str] = &[
    "function_definition",
    "function_declaration",
    "generator_function_declaration",
    "method_definition",
    "lambda",
    "arrow_function",
    "function_expression",
    "class_declaration",
    "class",
    "abstract_class_declaration",
];
pub(super) const FACTS: Facts = Facts {
    python: false,
    candidate,
    functions,
    parameters,
    mutation,
    rebound,
    shadowed: Some(shadowed_collections),
    scopes: SCRIPT_SCOPES,
    scan_kinds: SCAN_KINDS,
};

type Uses<'a> = FxHashMap<&'a str, Vec<Node<'a>>>;

fn candidate(parsed: &ParsedFile) -> bool {
    parsed.text.contains('=')
        || ["++", "--", "delete"].iter().any(|token| parsed.text.contains(token))
        || ARRAY_METHODS
            .iter()
            .chain(MAP_METHODS.iter())
            .any(|token| parsed.text.contains(token))
}

fn assigned_functions(declaration: Node<'_>) -> Vec<Node<'_>> {
    named_children(declaration)
        .into_iter()
        .filter_map(|member| {
            let value = member.child_by_field_name("value")?;
            let name = member.child_by_field_name("name")?;
            (matches!(value.kind(), "arrow_function" | "function_expression") && name.kind() == "identifier")
                .then_some(value)
        })
        .collect()
}

fn functions(parsed: &ParsedFile) -> Vec<(Node<'_>, &str)> {
    let mut functions = Vec::new();
    for declaration in top_level_statements(parsed) {
        if declaration.kind() == "function_declaration" {
            functions.push(declaration);
        } else if matches!(declaration.kind(), "lexical_declaration" | "variable_declaration") {
            functions.extend(assigned_functions(declaration));
        }
    }
    functions
        .into_iter()
        .map(|node| (node, parsed.function_name(node)))
        .filter(|(_, name)| !name.starts_with('_') && !name.starts_with("test"))
        .collect()
}

fn parameters(parsed: &ParsedFile, function: Node<'_>, shadowed: &FxHashSet<&str>) -> Params {
    let Some(parameters) = function.child_by_field_name("parameters") else {
        return Params::default();
    };
    let typed: FxHashMap<String, &'static str> = named_children(parameters)
        .into_iter()
        .filter_map(|group| {
            let name = group
                .child_by_field_name("pattern")
                .filter(|name| name.kind() == "identifier")?;
            let kind = collection_kind(parsed, group.child_by_field_name("type")?, shadowed)?;
            Some((parsed.node_text(name).to_string(), kind))
        })
        .collect();
    let collections = typed
        .iter()
        .filter(|(_, kind)| matches!(**kind, "array" | "map"))
        .map(|(name, _)| name.clone())
        .collect();
    let declared = typed.keys().cloned().collect();
    Params {
        declared,
        collections,
        typed,
    }
}

fn mutators(kind: &str) -> &'static [&'static str] {
    match kind {
        "array" => ARRAY_METHODS,
        "map" => MAP_METHODS,
        _ => &[],
    }
}

fn mutation<'a>(parsed: &'a ParsedFile, node: Node<'_>, params: &Params) -> Option<&'a str> {
    if node.kind() == "call_expression" {
        let callee = node
            .child_by_field_name("function")
            .filter(|node| node.kind() == "member_expression")?;
        let receiver = callee
            .child_by_field_name("object")
            .filter(|node| node.kind() == "identifier")?;
        let property = parsed.text_of(callee.child_by_field_name("property")).unwrap_or("");
        let name = parsed.node_text(receiver);
        let known = mutators(params.typed.get(name).copied()?).contains(&property);
        return known.then_some(name);
    }
    let target = match node.kind() {
        "assignment_expression" | "augmented_assignment_expression" => node.child_by_field_name("left"),
        "update_expression" => node.child_by_field_name("argument"),
        "unary_expression" if parsed.text_of(node.child_by_field_name("operator")) == Some("delete") => {
            node.child_by_field_name("argument")
        }
        _ => None,
    }
    .filter(|target| matches!(target.kind(), "member_expression" | "subscript_expression"))?;
    let receiver = target
        .child_by_field_name("object")
        .filter(|node| node.kind() == "identifier")?;
    let name = parsed.node_text(receiver);
    matches!(params.typed.get(name).copied(), Some("array" | "object")).then_some(name)
}

fn rebound<'a>(parsed: &'a ParsedFile, function: Node<'a>) -> FxHashSet<String> {
    own_nodes(function, SCRIPT_SCOPES, Some(SCAN_KINDS))
        .into_iter()
        .filter_map(|node| {
            let field = binding_field(node.kind());
            (!field.is_empty()).then(|| node.child_by_field_name(field))
        })
        .flat_map(|target| bound_names(parsed, target))
        .collect()
}

fn binding_field(kind: &str) -> &'static str {
    match kind {
        "variable_declarator" => "name",
        "for_in_statement" => "left",
        "catch_clause" => "parameter",
        "assignment_expression" | "augmented_assignment_expression" => "left",
        "update_expression" => "argument",
        _ => "",
    }
}

pub(super) fn identifier_uses(parsed: &ParsedFile) -> Uses<'_> {
    let mut uses = Uses::default();
    for node in parsed.nodes_of(&["identifier", "shorthand_property_identifier"]) {
        uses.entry(parsed.node_text(node)).or_default().push(node);
    }
    uses
}

fn reference(node: Node<'_>, declaration: Option<Node<'_>>) -> bool {
    Some(node) != declaration
        && node.parent().is_none_or(|parent| {
            parent.kind() != "call_expression" || parent.child_by_field_name("function") != Some(node)
        })
}

pub(super) fn callback_use(uses: &Uses<'_>, function: Node<'_>, name: &str) -> bool {
    let parent = function
        .parent()
        .filter(|parent| parent.kind() == "variable_declarator");
    let declaration = parent.map_or_else(
        || function.child_by_field_name("name"),
        |parent| parent.child_by_field_name("name"),
    );
    uses.get(name)
        .is_some_and(|nodes| nodes.iter().any(|node| reference(*node, declaration)))
}
