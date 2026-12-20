use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use super::model::{
    ARRAY_METHODS, Action, COLLECTION_METHODS, Globals, Kind, METHOD_CALLEE_KINDS, Mutation, PYTHON_COLLECTION_METHODS,
    mutation_lookup,
};
use crate::syntax::parsing::typed_subtree_nodes;
use crate::syntax::{ParsedFile, named_children, node_text};

const ITEM_KINDS: &[&str] = &["subscript", "subscript_expression", "member_expression"];
const BINDING_PARENTS: &[&str] = &[
    "parameters",
    "lambda_parameters",
    "pattern_list",
    "tuple_pattern",
    "list_splat_pattern",
    "as_pattern_target",
    "dictionary_splat_pattern",
    "typed_parameter",
    "formal_parameters",
    "array_pattern",
    "object_pattern",
    "pair_pattern",
    "rest_pattern",
    "assignment_pattern",
    "global_statement",
    "nonlocal_statement",
];
const BINDING_FIELDS: &[(&str, &str)] = &[
    ("assignment", "left"),
    ("for_statement", "left"),
    ("for_in_clause", "left"),
    ("for_in_statement", "left"),
    ("named_expression", "name"),
    ("default_parameter", "name"),
    ("typed_default_parameter", "name"),
    ("variable_declarator", "name"),
    ("required_parameter", "pattern"),
    ("optional_parameter", "pattern"),
    ("function_declaration", "name"),
    ("catch_clause", "parameter"),
    ("arrow_function", "parameter"),
];
const SHORTHAND_PATTERN: &str = "shorthand_property_identifier_pattern";

type Spans<'a> = FxHashMap<&'a str, Vec<Node<'a>>>;

fn record_binding<'a>(spans: &mut Spans<'a>, node: Option<Node<'a>>, names: &FxHashSet<&str>, text: &'a str) {
    let Some(node) = node.filter(|node| node.kind() == "identifier") else {
        return;
    };
    let name = node_text(text, node);
    if names.contains(name) {
        spans.entry(name).or_default().push(node);
    }
}

fn record_node_bindings<'a>(spans: &mut Spans<'a>, node: Node<'a>, names: &FxHashSet<&str>, text: &'a str) {
    if node.kind() == SHORTHAND_PATTERN && node.parent().is_some() {
        record_binding(spans, Some(node), names, text);
    }
    if BINDING_PARENTS.contains(&node.kind()) {
        for child in named_children(node) {
            record_binding(spans, Some(child), names, text);
        }
    }
    if let Some((_, field)) = BINDING_FIELDS.iter().find(|(kind, _)| *kind == node.kind()) {
        record_binding(spans, node.child_by_field_name(field), names, text);
    }
}

pub(super) fn binding_spans_for<'a>(parsed: &'a ParsedFile, names: &FxHashSet<&str>) -> Spans<'a> {
    let text = parsed.text.as_str();
    let mut kinds: Vec<&str> = BINDING_PARENTS.to_vec();
    kinds.extend(BINDING_FIELDS.iter().map(|(kind, _)| *kind));
    kinds.push(SHORTHAND_PATTERN);
    let mut spans: Spans<'a> = FxHashMap::default();
    for node in typed_subtree_nodes(parsed.root(), &kinds) {
        record_node_bindings(&mut spans, node, names, text);
    }
    spans
}

fn mutation<'a>(node: Node<'a>, name: &'a str, action: Action<'a>) -> Mutation<'a> {
    Mutation { node, name, action }
}

pub(super) fn written_target<'a>(
    node: Node<'a>,
    target: Option<Node<'a>>,
    globals: &Globals<'a>,
    text: &'a str,
) -> Option<Mutation<'a>> {
    let direct = target.and_then(|target| mutation_lookup(globals, target, text));
    if let Some((name, kinds)) = direct
        && kinds.contains(Kind::Rebinds)
    {
        return Some(mutation(node, name, Action::Reassigns));
    }
    let target = target?;
    if !ITEM_KINDS.contains(&target.kind()) {
        return None;
    }
    let mut root = Some(target);
    while let Some(current) = root {
        if !ITEM_KINDS.contains(&current.kind()) {
            break;
        }
        root = current
            .child_by_field_name("value")
            .or_else(|| current.child_by_field_name("object"));
    }
    let (name, kinds) = mutation_lookup(globals, root?, text)?;
    (!kinds.without(Kind::Rebinds).is_empty()).then_some(mutation(node, name, Action::ChangesItem))
}

pub(super) fn deleted_mutation<'a>(node: Node<'a>, globals: &Globals<'a>, text: &'a str) -> Option<Mutation<'a>> {
    let operator = node.child_by_field_name("operator");
    if node.kind() == "unary_expression" && operator.map(|operator| node_text(text, operator)) != Some("delete") {
        return None;
    }
    let target = node.child_by_field_name("argument").or_else(|| node.named_child(0))?;
    let targets = if target.kind() == "expression_list" {
        named_children(target)
    } else {
        vec![target]
    };
    targets
        .into_iter()
        .find_map(|each| written_target(node, Some(each), globals, text))
}

pub(super) fn called_mutation<'a>(node: Node<'a>, globals: &Globals<'a>, text: &'a str) -> Option<Mutation<'a>> {
    let callee = node.child_by_field_name("function")?;
    if !METHOD_CALLEE_KINDS.contains(&callee.kind()) {
        return None;
    }
    let (name, kinds) = mutation_lookup(globals, callee.child_by_field_name("object")?, text)?;
    let attribute = callee.child_by_field_name("attribute");
    let method = attribute.or_else(|| callee.child_by_field_name("property"))?;
    let method = node_text(text, method);
    let mutating = kinds.iter().any(|kind| match kind {
        Kind::PythonCollection => PYTHON_COLLECTION_METHODS.contains(&method),
        Kind::Array => ARRAY_METHODS.contains(&method),
        Kind::Collection => COLLECTION_METHODS.contains(&method),
        Kind::Rebinds | Kind::Object => false,
    });
    mutating.then_some(mutation(node, name, Action::Calls(method)))
}
