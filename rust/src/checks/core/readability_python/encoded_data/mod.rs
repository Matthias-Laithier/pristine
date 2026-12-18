mod literals;
mod values;
use super::contract::finding;
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::calls_of;
use crate::syntax::parsing::typed_subtree_nodes;
use crate::syntax::python_calls::{import_bindings, local_name};
use crate::syntax::python_scopes::{ancestors, own_nodes, parameters};
use crate::syntax::{Language, ParsedFile, children_by_field};
use std::collections::HashMap;
use tree_sitter::Node;

type Bindings<'tree> = HashMap<String, Option<Node<'tree>>>;
type Scopes<'tree> = HashMap<Node<'tree>, Bindings<'tree>>;
const MIN_RECORDS: usize = 5;
const MIN_ENTRIES: usize = 10;
const MIN_LENGTH: usize = 100;
const MAX_DEPTH: usize = 12;
const MAX_STRING_LENGTH: usize = 1_000_000;
const DECODERS: &[&str] = &["json.loads", "orjson.loads", "ujson.loads", "simplejson.loads"];
const BOUNDARIES: &[&str] = &[
    "function_definition",
    "lambda",
    "class_definition",
    "list_comprehension",
    "set_comprehension",
    "dictionary_comprehension",
    "generator_expression",
];
const TARGETS: &[&str] = &["assignment", "augmented_assignment", "for_statement", "for_in_clause"];

pub(crate) const ENCODED_DATA: FileCheck = FileCheck {
    check_id: "STR-31",
    title: "Encoded Python Data Structures",
    summary: concat!(
        "Outside tests, static JSON objects/arrays passed to json, orjson, ujson or simplejson loads, model_validate_json or validate_json. Follows single-assignment module and local names, aliases, literal + and strip(). ",
        "Also split on 10+ pipe-separated entries (100+ characters) or 5+ records with repeated fields separated by pipes, semicolons, commas, tabs or newlines."
    ),
    languages: CheckLanguages::PythonOnly,
    run: check_encoded_data,
};

fn assigned_value<'tree>(node: Node<'tree>, body: Option<Node<'tree>>) -> Option<Node<'tree>> {
    let mut statement = node.parent();
    if statement.is_some_and(|parent| parent.kind() == "expression_statement") {
        statement = statement.and_then(|parent| parent.parent());
    }
    if node.kind() != "assignment" || statement != body {
        return None;
    }
    node.child_by_field_name("right")
}
fn assignment_writes<'tree>(
    parsed: &ParsedFile,
    node: Node<'tree>,
    body: Option<Node<'tree>>,
) -> Vec<(String, Option<Node<'tree>>)> {
    let Some(left) = node.child_by_field_name("left") else {
        return Vec::new();
    };
    if matches!(left.kind(), "attribute" | "subscript") {
        return Vec::new();
    }
    if left.kind() != "identifier" {
        return typed_subtree_nodes(left, &["identifier"])
            .into_iter()
            .map(|name| (parsed.node_text(name).to_string(), None))
            .collect();
    }
    vec![(parsed.node_text(left).to_string(), assigned_value(node, body))]
}
fn writes<'tree>(
    parsed: &ParsedFile,
    node: Node<'tree>,
    body: Option<Node<'tree>>,
) -> Vec<(String, Option<Node<'tree>>)> {
    match node.kind() {
        kind if TARGETS.contains(&kind) => assignment_writes(parsed, node, body),
        "named_expression" | "function_definition" | "class_definition" => vec![(
            node.child_by_field_name("name")
                .map_or("", |name| parsed.node_text(name))
                .to_string(),
            None,
        )],
        "import_statement" | "import_from_statement" => children_by_field(node, "name")
            .into_iter()
            .map(|name| (local_name(&parsed.text, name), None))
            .collect(),
        "as_pattern_target" | "global_statement" | "nonlocal_statement" | "delete_statement" => {
            typed_subtree_nodes(node, &["identifier"])
                .into_iter()
                .map(|name| (parsed.node_text(name).to_string(), None))
                .collect()
        }
        _ => Vec::new(),
    }
}
fn insert_write<'tree>(result: &mut Bindings<'tree>, name: String, value: Option<Node<'tree>>) {
    result.entry(name).and_modify(|old| *old = None).or_insert(value);
}
fn bindings<'tree>(parsed: &ParsedFile, scope: Node<'tree>) -> Bindings<'tree> {
    let mut result: Bindings<'tree> = parameters(&parsed.text, scope)
        .into_keys()
        .map(|name| (name, None))
        .collect();
    let body = if scope.kind() == "module" {
        Some(scope)
    } else {
        scope.child_by_field_name("body")
    };
    for node in own_nodes(scope, BOUNDARIES, None) {
        for (name, value) in writes(parsed, node, body) {
            insert_write(&mut result, name, value);
        }
    }
    result
}
fn scope_value<'tree>(
    parsed: &ParsedFile,
    node: Node<'tree>,
    scope: Node<'tree>,
    scopes: &mut Scopes<'tree>,
) -> Option<Option<Node<'tree>>> {
    let scope_bindings = scopes.entry(scope).or_insert_with(|| bindings(parsed, scope));
    let value = scope_bindings.get(parsed.node_text(node))?;
    Some((*value).filter(|value| value.end_byte() <= node.start_byte()))
}
pub(super) fn lookup<'tree>(parsed: &ParsedFile, node: Node<'tree>, scopes: &mut Scopes<'tree>) -> Option<Node<'tree>> {
    for scope in ancestors(node) {
        if scope.kind() != "module" && !BOUNDARIES.contains(&scope.kind()) {
            continue;
        }
        if matches!(scope.kind(), "class_definition" | "lambda") {
            return None;
        }
        if let Some(value) = scope_value(parsed, node, scope, scopes) {
            return value;
        }
    }
    None
}
fn check_encoded_data(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language != Language::Python
        || parsed.is_test
        || !["loads", "validate_json", "split"]
            .iter()
            .any(|token| parsed.text.contains(token))
    {
        return Vec::new();
    }
    let bindings = import_bindings(parsed);
    let mut scopes = Scopes::default();
    calls_of(parsed, "call")
        .into_iter()
        .filter_map(|(call, name, arguments)| {
            let message = values::message(parsed, &bindings, &mut scopes, call, name.as_ref(), &arguments)?;
            Some(finding(parsed, call, "STR-31", Severity::Error, message))
        })
        .collect()
}
