use std::collections::HashMap;

use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::calls_of;
use crate::syntax::python_calls::{import_bindings, qualified_callee};
use crate::syntax::{Language, ParsedFile};

use bindings::lookup;
use literals::literal;

use super::contract::finding;

mod bindings;
mod literals;

type Bindings<'tree> = std::collections::HashMap<String, Option<Node<'tree>>>;
type Scopes<'tree> = std::collections::HashMap<Node<'tree>, Bindings<'tree>>;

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
        "Outside tests, static JSON objects/arrays passed to json, orjson, ujson or simplejson loads, model_validate_json ",
        "or validate_json. Follows single-assignment module and local names, aliases, literal + and strip(). ",
        "Also split on 10+ pipe-separated entries (100+ characters) or 5+ records with repeated fields ",
        "separated by pipes, semicolons, commas, tabs or newlines."
    ),
    languages: CheckLanguages::PythonOnly,
    run: check_encoded_data,
};

fn stripped<'tree>(parsed: &ParsedFile, node: Node<'tree>, scopes: &mut Scopes<'tree>, depth: usize) -> Option<String> {
    let method = node.child_by_field_name("function")?;
    let arguments = node.child_by_field_name("arguments")?;
    let attribute = method.child_by_field_name("attribute");
    if arguments.named_child_count() != 0 || attribute.map(|node| parsed.node_text(node)) != Some("strip") {
        return None;
    }
    let value = static_string(parsed, method.child_by_field_name("object"), scopes, depth + 1)?;
    Some(value.trim().to_string())
}

fn concat<'tree>(parsed: &ParsedFile, node: Node<'tree>, scopes: &mut Scopes<'tree>, depth: usize) -> Option<String> {
    let left = static_string(parsed, node.child_by_field_name("left"), scopes, depth + 1)?;
    let right = static_string(parsed, node.child_by_field_name("right"), scopes, depth + 1)?;
    (left.chars().count() + right.chars().count() <= MAX_STRING_LENGTH).then_some(left + &right)
}

fn static_string<'tree>(
    parsed: &ParsedFile,
    node: Option<Node<'tree>>,
    scopes: &mut Scopes<'tree>,
    depth: usize,
) -> Option<String> {
    let node = node.filter(|_| depth < MAX_DEPTH)?;
    match node.kind() {
        "identifier" => static_string(parsed, lookup(parsed, node, scopes), scopes, depth + 1),
        "parenthesized_expression" if node.named_child_count() == 1 => {
            static_string(parsed, node.named_child(0), scopes, depth + 1)
        }
        "string" | "concatenated_string" => literal(parsed.node_text(node)),
        "binary_operator"
            if node
                .child_by_field_name("operator")
                .map(|operator| parsed.node_text(operator))
                == Some("+") =>
        {
            concat(parsed, node, scopes, depth)
        }
        "call" => stripped(parsed, node, scopes, depth),
        _ => None,
    }
}

fn structured_json(value: Option<String>) -> bool {
    let Some(value) = value else {
        return false;
    };
    value.trim_start().starts_with(['[', '{'])
        && serde_json::from_str::<serde_json::Value>(&value).is_ok_and(|parsed| parsed.is_array() || parsed.is_object())
}

fn packed_records<'tree>(
    parsed: &ParsedFile,
    call: Node<'tree>,
    separator: Option<String>,
    scopes: &mut Scopes<'tree>,
) -> bool {
    let Some(separator) = separator.filter(|separator| matches!(separator.as_str(), "|" | ";" | "\n" | "\t" | ","))
    else {
        return false;
    };
    let Some(value) = call
        .child_by_field_name("function")
        .and_then(|method| method.child_by_field_name("object"))
        .and_then(|receiver| static_string(parsed, Some(receiver), scopes, 0))
    else {
        return false;
    };
    let rows: Vec<&str> = value
        .split(separator.as_str())
        .filter(|row| !row.trim().is_empty())
        .collect();
    rows.len() >= MIN_RECORDS
        && ((separator == "|" && value.chars().count() >= MIN_LENGTH && rows.len() >= MIN_ENTRIES)
            || [":", "=", ",", "\t"]
                .into_iter()
                .filter(|field| *field != separator.as_str())
                .any(|field| rows.iter().all(|row| row.contains(field))))
}

fn input<'tree>(parsed: &ParsedFile, arguments: &[Node<'tree>]) -> Option<Node<'tree>> {
    for argument in arguments {
        if argument.kind() == "comment" {
            continue;
        }
        if argument.kind() != "keyword_argument" {
            return Some(*argument);
        }
        let name = argument
            .child_by_field_name("name")
            .map(|name| parsed.node_text(name))?;
        if matches!(name, "s" | "json_data" | "data" | "sep") {
            return argument.child_by_field_name("value");
        }
    }
    None
}

fn message<'a>(
    parsed: &ParsedFile,
    bindings: &HashMap<String, String>,
    scopes: &mut Scopes<'a>,
    call: Node<'a>,
    name: &str,
    arguments: &[Node<'a>],
) -> Option<&'static str> {
    let qualified = qualified_callee(name, bindings);
    let target = qualified.as_deref().unwrap_or(name);
    let decoder =
        DECODERS.contains(&target) || name.ends_with(".model_validate_json") || name.ends_with(".validate_json");
    if name.ends_with(".split")
        && packed_records(
            parsed,
            call,
            static_string(parsed, input(parsed, arguments), scopes, 0),
            scopes,
        )
    {
        return Some("replace the delimiter-packed string with a structured collection");
    }
    if decoder && structured_json(static_string(parsed, input(parsed, arguments), scopes, 0)) {
        return Some("use a typed constructor or collection literal instead of decoding source-defined JSON");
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
            let message = message(parsed, &bindings, &mut scopes, call, name.as_ref(), &arguments)?;
            Some(finding(parsed, call, "STR-31", Severity::Error, message))
        })
        .collect()
}
