use super::literals::literal;
use super::{DECODERS, MAX_DEPTH, MAX_STRING_LENGTH, MIN_ENTRIES, MIN_LENGTH, MIN_RECORDS, Scopes, lookup};
use crate::syntax::ParsedFile;
use crate::syntax::python_calls::qualified_callee;
use std::collections::HashMap;
use tree_sitter::Node;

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
pub(super) fn message<'a>(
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
