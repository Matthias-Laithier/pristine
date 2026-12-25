use std::num::NonZeroU16;
use std::sync::OnceLock;

use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use super::script_types::{ARRAY_METHODS, MAP_METHODS, SCAN_KINDS, collection_kind, shadowed_collections};
use super::{Facts, Params};
use crate::clients::script_calls::bound_names;
use crate::syntax::fields::{FieldIds, child_by_field_id, field_ids};
use crate::syntax::parsing::top_level_statements;
use crate::syntax::python_scopes::own_nodes;
use crate::syntax::{Language, ParsedFile, named_children};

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

fn candidate(parsed: &ParsedFile) -> bool {
    parsed.text.contains('=')
        || ["++", "--", "delete"].iter().any(|token| parsed.text.contains(token))
        || ARRAY_METHODS
            .iter()
            .chain(MAP_METHODS.iter())
            .any(|token| parsed.text.contains(token))
}

fn assigned_functions<'a>(declaration: Node<'a>, lang: Language, fields: &FieldIds) -> Vec<Node<'a>> {
    named_children(declaration)
        .into_iter()
        .filter_map(|member| {
            let value = child_by_field_id(member, fields.value)?;
            let name = child_by_field_id(member, fields.name)?;
            let vkind = crate::syntax::kind_name(lang, value.kind_id());
            let nkind = crate::syntax::kind_name(lang, name.kind_id());
            (matches!(vkind, "arrow_function" | "function_expression") && nkind == "identifier").then_some(value)
        })
        .collect()
}

fn functions(parsed: &ParsedFile) -> Vec<(Node<'_>, &str)> {
    let fields = field_ids(parsed.language);
    let mut functions = Vec::new();
    for declaration in top_level_statements(parsed) {
        let kind = parsed.kind_of(declaration);
        if kind == "function_declaration" {
            functions.push(declaration);
        } else if matches!(kind, "lexical_declaration" | "variable_declaration") {
            functions.extend(assigned_functions(declaration, parsed.language, fields));
        }
    }
    functions
        .into_iter()
        .map(|node| (node, parsed.function_name(node)))
        .filter(|(_, name)| !name.starts_with('_') && !name.starts_with("test"))
        .collect()
}

fn parameters(parsed: &ParsedFile, function: Node<'_>, shadowed: &FxHashSet<&str>) -> Params {
    let fields = field_ids(parsed.language);
    let Some(parameters) = child_by_field_id(function, fields.parameters) else {
        return Params::default();
    };
    let typed: FxHashMap<String, &'static str> = named_children(parameters)
        .into_iter()
        .filter_map(|group| {
            let name = child_by_field_id(group, fields.pattern).filter(|name| parsed.kind_of(*name) == "identifier")?;
            let kind = collection_kind(parsed, child_by_field_id(group, fields.type_field)?, shadowed)?;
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
    let fields = field_ids(parsed.language);
    let kind = parsed.kind_of(node);
    if kind == "call_expression" {
        let callee = child_by_field_id(node, fields.function).filter(|n| parsed.kind_of(*n) == "member_expression")?;
        let receiver = child_by_field_id(callee, fields.object).filter(|n| parsed.kind_of(*n) == "identifier")?;
        let prop = child_by_field_id(callee, property_field_id(parsed.language));
        let property = parsed.text_of(prop).unwrap_or("");
        let name = parsed.node_text(receiver);
        let known = mutators(params.typed.get(name).copied()?).contains(&property);
        return known.then_some(name);
    }
    let target = match kind {
        "assignment_expression" | "augmented_assignment_expression" => child_by_field_id(node, fields.left),
        "update_expression" => child_by_field_id(node, fields.argument),
        "unary_expression" if parsed.text_of(child_by_field_id(node, fields.operator)) == Some("delete") => {
            child_by_field_id(node, fields.argument)
        }
        _ => None,
    }
    .filter(|target| matches!(parsed.kind_of(*target), "member_expression" | "subscript_expression"))?;
    let receiver = child_by_field_id(target, fields.object).filter(|n| parsed.kind_of(*n) == "identifier")?;
    let name = parsed.node_text(receiver);
    matches!(params.typed.get(name).copied(), Some("array" | "object")).then_some(name)
}

fn rebound<'a>(parsed: &'a ParsedFile, function: Node<'a>) -> FxHashSet<String> {
    let fields = field_ids(parsed.language);
    own_nodes(function, SCRIPT_SCOPES, Some(SCAN_KINDS))
        .into_iter()
        .filter_map(|node| {
            binding_field_id(fields, parsed.kind_of(node)).map(|field| child_by_field_id(node, Some(field)))
        })
        .flat_map(|target| bound_names(parsed, target))
        .collect()
}

fn binding_field_id(fields: &FieldIds, kind: &str) -> Option<NonZeroU16> {
    match kind {
        "variable_declarator" => fields.name,
        "for_in_statement" | "assignment_expression" | "augmented_assignment_expression" => fields.left,
        "catch_clause" => fields.parameter,
        "update_expression" => fields.argument,
        _ => None,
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
    let target = function
        .parent()
        .filter(|parent| parent.kind() == "variable_declarator")
        .unwrap_or(function);
    let declaration = target.child_by_field_name("name");
    uses.get(name)
        .is_some_and(|nodes| nodes.iter().any(|node| reference(*node, declaration)))
}
