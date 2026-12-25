mod bindings;

pub(super) use self::bindings::binding_spans_in_scopes;

use tree_sitter::Node;

use super::model::{
    ARRAY_METHODS, Action, COLLECTION_METHODS, Globals, Kind, METHOD_CALLEE_KINDS, Mutation, PYTHON_COLLECTION_METHODS,
    mutation_lookup,
};
use crate::syntax::fields::{FieldIds, child_by_field_id};
use crate::syntax::{Language, named_children, node_text};
use std::num::NonZeroU16;
use std::sync::OnceLock;

const ITEM_KINDS: &[&str] = &["subscript", "subscript_expression", "member_expression"];

fn property_field_id(language: Language) -> Option<NonZeroU16> {
    static IDS: OnceLock<[Option<NonZeroU16>; 5]> = OnceLock::new();
    let table = IDS.get_or_init(|| {
        [
            Language::Python.ts_language().field_id_for_name("property"),
            Language::TypeScript.ts_language().field_id_for_name("property"),
            Language::Tsx.ts_language().field_id_for_name("property"),
            Language::JavaScript.ts_language().field_id_for_name("property"),
            Language::Rust.ts_language().field_id_for_name("property"),
        ]
    });
    table[language as usize]
}

fn mutation<'a>(node: Node<'a>, name: &'a str, action: Action<'a>) -> Mutation<'a> {
    Mutation { node, name, action }
}

pub(super) fn written_target<'a>(
    node: Node<'a>,
    target: Option<Node<'a>>,
    globals: &Globals<'a>,
    text: &'a str,
    fields: &FieldIds,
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
        root = child_by_field_id(current, fields.value).or_else(|| child_by_field_id(current, fields.object));
    }
    let (name, kinds) = mutation_lookup(globals, root?, text)?;
    (!kinds.without(Kind::Rebinds).is_empty()).then_some(mutation(node, name, Action::ChangesItem))
}

pub(super) fn deleted_mutation<'a>(
    node: Node<'a>,
    globals: &Globals<'a>,
    text: &'a str,
    fields: &FieldIds,
) -> Option<Mutation<'a>> {
    let operator = child_by_field_id(node, fields.operator);
    if node.kind() == "unary_expression" && operator.map(|operator| node_text(text, operator)) != Some("delete") {
        return None;
    }
    let target = child_by_field_id(node, fields.argument).or_else(|| node.named_child(0))?;
    let targets = if target.kind() == "expression_list" {
        named_children(target)
    } else {
        vec![target]
    };
    targets
        .into_iter()
        .find_map(|each| written_target(node, Some(each), globals, text, fields))
}

pub(super) fn called_mutation<'a>(
    node: Node<'a>,
    globals: &Globals<'a>,
    text: &'a str,
    fields: &FieldIds,
    language: Language,
) -> Option<Mutation<'a>> {
    let callee = child_by_field_id(node, fields.function)?;
    if !METHOD_CALLEE_KINDS.contains(&callee.kind()) {
        return None;
    }
    let (name, kinds) = mutation_lookup(globals, child_by_field_id(callee, fields.object)?, text)?;
    let attribute = child_by_field_id(callee, fields.attribute);
    let method = attribute.or_else(|| child_by_field_id(callee, property_field_id(language)))?;
    let method = node_text(text, method);
    let mutating = kinds.iter().any(|kind| match kind {
        Kind::PythonCollection => PYTHON_COLLECTION_METHODS.contains(&method),
        Kind::Array => ARRAY_METHODS.contains(&method),
        Kind::Collection => COLLECTION_METHODS.contains(&method),
        Kind::Rebinds | Kind::Object => false,
    });
    mutating.then_some(mutation(node, name, Action::Calls(method)))
}
