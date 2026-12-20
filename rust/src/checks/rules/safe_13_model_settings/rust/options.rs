use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::FxHashMap;
use tree_sitter::Node;

use super::super::bindings::has_python_model_family;
use crate::syntax::calls::{callee_of, compact_str};
use crate::syntax::{ParsedFile, named_children};

pub(super) const SETTING_KEYS: &[&str] = &[
    "model",
    "temperature",
    "max_tokens",
    "top_p",
    "frequency_penalty",
    "presence_penalty",
];
const NO_NEUTRAL: f64 = f64::NAN;
pub(super) const SAMPLING: &[(&str, f64)] = &[
    ("temperature", 0.0),
    ("max_tokens", NO_NEUTRAL),
    ("top_p", 1.0),
    ("frequency_penalty", 0.0),
    ("presence_penalty", 0.0),
];
const CONVERSION_METHODS: &[&str] = &["into", "to_string", "to_owned"];
const STRING_CONSTRUCTORS: &[&str] = &["String::from", "std::string::String::from"];
const NUMBER_KINDS: &[&str] = &["integer_literal", "float_literal", "unary_expression"];
const NUMERIC_SUFFIXES: &[&str] = &[
    "f64", "f32", "i128", "u128", "isize", "usize", "i64", "u64", "i32", "u32", "i16", "u16", "i8", "u8",
];
static IDENTIFIER_TOKEN: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\A[\w.:@/-]+\z").ok());
static VENDOR_PREFIXED: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\A[\w.-]+/[\w.:@-]+\z").ok());
static ADDITIONAL_MODEL_FAMILY: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)command|deepseek|\bo[134](?:-[\w.]+)+\b").ok());

fn matches(regex: &LazyLock<Option<Regex>>, text: &str) -> bool {
    regex.as_ref().is_some_and(|regex| regex.is_match(text))
}

fn conversion_receiver<'a>(parsed: &ParsedFile, call: Node<'a>, function: Node<'a>) -> Option<Node<'a>> {
    if function.kind() != "field_expression" {
        return None;
    }
    let method = function.child_by_field_name("field")?;
    if !CONVERSION_METHODS.contains(&parsed.node_text(method)) {
        return None;
    }
    let arguments = call.child_by_field_name("arguments")?;
    if arguments.named_child_count() != 0 {
        return None;
    }
    function.child_by_field_name("value")
}

fn string_node<'a>(parsed: &ParsedFile, node: Node<'a>) -> Option<Node<'a>> {
    if matches!(node.kind(), "string_literal" | "raw_string_literal") {
        return Some(node);
    }
    if matches!(node.kind(), "parenthesized_expression" | "reference_expression") {
        return string_node(parsed, node.named_child(0)?);
    }
    if node.kind() != "call_expression" {
        return None;
    }
    let function = node.child_by_field_name("function")?;
    if let Some(receiver) = conversion_receiver(parsed, node, function) {
        return string_node(parsed, receiver);
    }
    let callee = callee_of(&parsed.text, node);
    if !STRING_CONSTRUCTORS.contains(&callee.trim_start_matches("::")) {
        return None;
    }
    let arguments = node.child_by_field_name("arguments")?;
    if arguments.named_child_count() != 1 {
        return None;
    }
    string_node(parsed, arguments.named_child(0)?)
}

fn string_text<'a>(parsed: &'a ParsedFile, node: Node<'_>) -> Option<&'a str> {
    let node = string_node(parsed, node)?;
    if node.named_child_count() != 1 {
        return None;
    }
    let content = node.named_child(0)?;
    (content.kind() == "string_content").then(|| parsed.node_text(content))
}

pub(super) fn is_model(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let Some(text) = string_text(parsed, node) else {
        return false;
    };
    let known_family = has_python_model_family(text) || matches(&ADDITIONAL_MODEL_FAMILY, text);
    matches(&IDENTIFIER_TOKEN, text) && (known_family || matches(&VENDOR_PREFIXED, text))
}

fn trim_numeric_suffix(text: &str) -> &str {
    NUMERIC_SUFFIXES
        .iter()
        .find_map(|suffix| text.strip_suffix(suffix))
        .unwrap_or(text)
}

fn numeric_value(parsed: &ParsedFile, node: Node<'_>) -> Option<f64> {
    if !NUMBER_KINDS.contains(&node.kind()) {
        return None;
    }
    let compact = compact_str(parsed.node_text(node)).replace('_', "");
    trim_numeric_suffix(&compact).parse().ok()
}

pub(super) fn is_tuned(parsed: &ParsedFile, node: Node<'_>, neutral: f64) -> bool {
    numeric_value(parsed, node).is_some_and(|value| value != neutral)
}

pub(super) fn struct_options<'a>(parsed: &'a ParsedFile, node: Node<'a>) -> FxHashMap<&'a str, Node<'a>> {
    let Some(body) = node.child_by_field_name("body") else {
        return FxHashMap::default();
    };
    let mut values = FxHashMap::default();
    for index in 0..body.named_child_count() {
        let Some(field) = body.named_child(index as u32) else {
            continue;
        };
        if field.kind() != "field_initializer" {
            continue;
        }
        let (Some(name_node), Some(value)) = (field.child_by_field_name("field"), field.child_by_field_name("value"))
        else {
            continue;
        };
        let name = parsed.node_text(name_node);
        if SETTING_KEYS.contains(&name) {
            values.insert(name, value);
        }
    }
    values
}

pub(super) fn call_options<'a>(parsed: &'a ParsedFile, call: Node<'a>) -> Option<FxHashMap<&'a str, Node<'a>>> {
    let function = call.child_by_field_name("function")?;
    if function.kind() != "field_expression" {
        return None;
    }
    let name = parsed.node_text(function.child_by_field_name("field")?);
    if !SETTING_KEYS.contains(&name) {
        return None;
    }
    let arguments = call.child_by_field_name("arguments")?;
    if arguments.named_child_count() != 1 {
        return None;
    }
    let mut values = FxHashMap::default();
    values.insert(name, arguments.named_child(0)?);
    Some(values)
}

fn object_tokens<'a>(parsed: &ParsedFile, tokens: Node<'a>) -> Option<Node<'a>> {
    if parsed.node_text(tokens).starts_with('{') {
        return Some(tokens);
    }
    named_children(tokens)
        .into_iter()
        .find(|node| node.kind() == "token_tree" && parsed.node_text(*node).starts_with('{'))
}

fn json_object<'a>(parsed: &ParsedFile, node: Node<'a>) -> Option<Node<'a>> {
    let macro_text = parsed.node_text(node.child_by_field_name("macro")?);
    if !macro_text.contains("json") {
        return None;
    }
    let name = compact_str(macro_text);
    if name.trim_start_matches("::") != "serde_json::json" {
        return None;
    }
    let tokens = (0..node.named_child_count())
        .filter_map(|index| node.named_child(index as u32))
        .find(|child| child.kind() == "token_tree")?;
    object_tokens(parsed, tokens)
}

pub(super) fn json_options<'a>(parsed: &'a ParsedFile, node: Node<'a>) -> Option<FxHashMap<&'a str, Node<'a>>> {
    let object = json_object(parsed, node)?;
    Some(
        named_children(object)
            .into_iter()
            .filter_map(|key| {
                let name = string_text(parsed, key)?;
                if key.next_sibling()?.kind() != ":" {
                    return None;
                }
                let value = key.next_named_sibling()?;
                SETTING_KEYS.contains(&name).then_some((name, value))
            })
            .collect(),
    )
}
