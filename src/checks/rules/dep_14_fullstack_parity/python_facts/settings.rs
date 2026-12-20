use rustc_hash::FxHashMap;
use tree_sitter::Node;

use super::routes::{dotted_name, keyword_string};
use crate::checks::composition::architecture_b::common::{named_children, python_string_value};
use crate::syntax::node_text;

fn unwrap_statement(node: Node<'_>) -> Node<'_> {
    match node.kind() {
        "decorated_definition" => node.child_by_field_name("definition").unwrap_or(node),
        _ => node,
    }
}

pub(super) fn assignment(node: Node<'_>) -> Option<Node<'_>> {
    let statement = unwrap_statement(node);
    match statement.kind() {
        "assignment" => Some(statement),
        "expression_statement" => named_children(statement)
            .into_iter()
            .find(|child| child.kind() == "assignment"),
        _ => None,
    }
}

fn assignment_pair<'a>(text: &str, node: Node<'a>) -> Option<(String, Option<Node<'a>>, bool)> {
    let assignment = assignment(node)?;
    let left = assignment.child_by_field_name("left")?;
    let right = assignment.child_by_field_name("right");
    let annotated = assignment.child_by_field_name("type").is_some();
    if left.kind() != "identifier" || !annotated && right.is_some_and(|value| value.kind() == "assignment") {
        return None;
    }
    Some((node_text(text, left).to_string(), right, annotated))
}

fn config_prefix(text: &str, body: Node<'_>) -> String {
    named_children(body)
        .into_iter()
        .find_map(|statement| {
            let (name, value, _) = assignment_pair(text, statement)?;
            if name != "env_prefix" {
                return None;
            }
            value
                .and_then(|value| python_string_value(text, value))
                .filter(|prefix| !prefix.is_empty())
        })
        .unwrap_or_default()
}

fn dict_env_prefix(text: &str, dictionary: Node<'_>) -> String {
    named_children(dictionary)
        .into_iter()
        .find_map(|pair| {
            if pair.kind() != "pair" {
                return None;
            }
            let key = pair.child_by_field_name("key")?;
            if python_string_value(text, key).as_deref() != Some("env_prefix") {
                return None;
            }
            Some(
                pair.child_by_field_name("value")
                    .and_then(|value| python_string_value(text, value))
                    .unwrap_or_default(),
            )
        })
        .unwrap_or_default()
}

fn config_class_prefix(text: &str, statement: Node<'_>) -> Option<String> {
    let statement = unwrap_statement(statement);
    if statement.kind() != "class_definition"
        || !statement
            .child_by_field_name("name")
            .is_some_and(|name| node_text(text, name) == "Config")
    {
        return None;
    }
    let body = statement.child_by_field_name("body")?;
    let prefix = config_prefix(text, body);
    (!prefix.is_empty()).then_some(prefix)
}

fn model_config_prefix(text: &str, statement: Node<'_>) -> Option<String> {
    let (name, value, _) = assignment_pair(text, statement)?;
    if name != "model_config" {
        return None;
    }
    let value = value?;
    match value.kind() {
        "call" => Some(keyword_string(text, value, "env_prefix")),
        "dictionary" => Some(dict_env_prefix(text, value)),
        _ => None,
    }
}

fn env_prefix(text: &str, class: Node<'_>) -> String {
    let Some(body) = class.child_by_field_name("body") else {
        return String::new();
    };
    named_children(body)
        .into_iter()
        .find_map(|statement| config_class_prefix(text, statement).or_else(|| model_config_prefix(text, statement)))
        .unwrap_or_default()
}

fn annotation_is_class_var(text: &str, annotation: Node<'_>) -> bool {
    let unwrapped = if annotation.kind() == "type" {
        named_children(annotation).into_iter().next().unwrap_or(annotation)
    } else {
        annotation
    };
    let base = if matches!(unwrapped.kind(), "subscript" | "generic_type") {
        unwrapped
            .child_by_field_name("object")
            .or_else(|| unwrapped.child_by_field_name("type"))
            .or_else(|| unwrapped.child_by_field_name("value"))
            .or_else(|| named_children(unwrapped).into_iter().next())
            .unwrap_or(unwrapped)
    } else {
        unwrapped
    };
    dotted_name(text, base).is_some_and(|name| name.rsplit('.').next() == Some("ClassVar"))
        || node_text(text, base).trim_end().ends_with("ClassVar")
}

fn is_settings_class(text: &str, class: Node<'_>) -> bool {
    let Some(superclasses) = class.child_by_field_name("superclasses") else {
        return false;
    };
    named_children(superclasses)
        .into_iter()
        .any(|base| dotted_name(text, base).is_some_and(|name| name.ends_with("BaseSettings")))
}

fn record_field(text: &str, statement: Node<'_>, prefix: &str, fields: &mut FxHashMap<String, (usize, String)>) {
    let Some((annotation, target)) = assignment(statement).and_then(|assignment| {
        let annotation = assignment.child_by_field_name("type")?;
        let target = assignment.child_by_field_name("left")?;
        (target.kind() == "identifier").then_some((annotation, target))
    }) else {
        return;
    };
    let name = node_text(text, target);
    if annotation_is_class_var(text, annotation) || name.starts_with('_') || name == "model_config" {
        return;
    }
    fields
        .entry(format!("{prefix}{name}").to_lowercase())
        .or_insert_with(|| (statement.start_position().row + 1, name.to_string()));
}

pub(super) fn record_settings_class(text: &str, class: Node<'_>, fields: &mut FxHashMap<String, (usize, String)>) {
    if !is_settings_class(text, class) {
        return;
    }
    let prefix = env_prefix(text, class);
    let Some(body) = class.child_by_field_name("body") else {
        return;
    };
    for statement in named_children(body) {
        record_field(text, statement, &prefix, fields);
    }
}
