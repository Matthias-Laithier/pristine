use super::model::{Bindings, DestructuredParamEntry, ParamEntry};
use super::syntax::property_key_name;
use crate::checks::boundaries::data_flow::common::{first_non_comment_child, script_string_literal};
use crate::syntax::{ParsedFile, named_children};
use tree_sitter::Node;

pub(crate) fn object_type_props(parsed: &ParsedFile, type_ann: Option<Node<'_>>) -> Bindings {
    let Some(object_type) = type_ann.and_then(|type_ann| {
        named_children(type_ann)
            .into_iter()
            .find(|child| child.kind() == "object_type")
    }) else {
        return Bindings::default();
    };
    named_children(object_type)
        .into_iter()
        .filter_map(|signature| {
            if signature.kind() != "property_signature" {
                return None;
            }
            let key = signature.child_by_field_name("name")?;
            let name = if key.kind() == "string" {
                script_string_literal(parsed, Some(key))
            } else {
                parsed.text_of(Some(key)).map(str::to_string)
            }?;
            let annotation = parsed.text_of(signature.child_by_field_name("type"))?;
            Some((name, annotation.to_string()))
        })
        .collect()
}
fn pattern_target(value: Node<'_>) -> Option<Node<'_>> {
    if value.kind() == "assignment_pattern" {
        value.child_by_field_name("left")
    } else {
        Some(value)
    }
}
pub(crate) fn pattern_entry<'tree>(parsed: &ParsedFile, child: Node<'tree>) -> ParamEntry<'tree> {
    match child.kind() {
        "shorthand_property_identifier_pattern" => {
            let name = parsed.text_of(Some(child)).map(str::to_string);
            (name.clone(), name, None)
        }
        "object_assignment_pattern" => {
            let name = parsed.text_of(child.child_by_field_name("left")).map(str::to_string);
            (name.clone(), name, child.child_by_field_name("right"))
        }
        "pair_pattern" => {
            let property = property_key_name(parsed, child.child_by_field_name("key"));
            let value = child.child_by_field_name("value");
            let default = value
                .filter(|value| value.kind() == "assignment_pattern")
                .and_then(|value| value.child_by_field_name("right"));
            let target = value.and_then(pattern_target);
            let local = target
                .filter(|target| target.kind() == "identifier")
                .and_then(|target| parsed.text_of(Some(target)))
                .map(str::to_string);
            (local, property, default)
        }
        _ => (None, None, None),
    }
}
pub(crate) fn destructured_env_alias(parsed: &ParsedFile, pattern: Node<'_>) -> Option<String> {
    named_children(pattern).into_iter().find_map(|child| {
        let (local, property, _) = pattern_entry(parsed, child);
        if property.as_deref() == Some("env") {
            local
        } else {
            None
        }
    })
}
fn rest_alias(parsed: &ParsedFile, child: Node<'_>) -> Option<String> {
    (child.kind() == "rest_pattern").then_some(())?;
    let inner = first_non_comment_child(child).filter(|inner| inner.kind() == "identifier")?;
    parsed.text_of(Some(inner)).map(str::to_string)
}
pub(crate) fn destructured_rest_alias(parsed: &ParsedFile, pattern: Node<'_>) -> Option<String> {
    named_children(pattern)
        .into_iter()
        .find_map(|child| rest_alias(parsed, child))
}
pub(crate) fn extract_script_param<'tree>(parsed: &ParsedFile, param: Node<'tree>) -> ParamEntry<'tree> {
    match param.kind() {
        "identifier" => (parsed.text_of(Some(param)).map(str::to_string), None, None),
        "assignment_pattern" => {
            let left = param.child_by_field_name("left");
            let name = left
                .filter(|left| left.kind() == "identifier")
                .and_then(|left| parsed.text_of(Some(left)))
                .map(str::to_string);
            (name, None, param.child_by_field_name("right"))
        }
        "required_parameter" | "optional_parameter" => {
            let pattern = param.child_by_field_name("pattern");
            let name = pattern
                .filter(|pattern| pattern.kind() == "identifier")
                .and_then(|pattern| parsed.text_of(Some(pattern)))
                .map(str::to_string);
            (
                name,
                parsed.text_of(param.child_by_field_name("type")).map(str::to_string),
                param.child_by_field_name("value"),
            )
        }
        _ => (None, None, None),
    }
}
pub(crate) fn param_object_pattern<'tree>(param: Node<'tree>) -> Option<Node<'tree>> {
    let pattern = if param.kind() == "object_pattern" {
        Some(param)
    } else {
        param
            .child_by_field_name("pattern")
            .or_else(|| param.child_by_field_name("left"))
    }?;
    (pattern.kind() == "object_pattern").then_some(pattern)
}
pub(crate) fn destructured_param_entries<'tree>(
    parsed: &ParsedFile,
    param: Node<'tree>,
) -> Vec<DestructuredParamEntry<'tree>> {
    let Some(pattern) = param_object_pattern(param) else {
        return Vec::new();
    };
    let prop_types = object_type_props(parsed, param.child_by_field_name("type"));
    named_children(pattern)
        .into_iter()
        .filter_map(|child| {
            let (local, property, default) = pattern_entry(parsed, child);
            let (local, property) = (local?, property?);
            Some((local, property.clone(), prop_types.get(&property).cloned(), default))
        })
        .collect()
}
fn child_key(parsed: &ParsedFile, child: Node<'_>) -> Option<String> {
    match child.kind() {
        "shorthand_property_identifier_pattern" => parsed.text_of(Some(child)).map(str::to_string),
        "object_assignment_pattern" => child
            .child_by_field_name("left")
            .filter(|left| left.kind() == "shorthand_property_identifier_pattern")
            .and_then(|left| parsed.text_of(Some(left)))
            .map(str::to_string),
        "pair_pattern" => property_key_name(parsed, child.child_by_field_name("key")),
        _ => None,
    }
}
pub(crate) fn destructured_keys(parsed: &ParsedFile, pattern: Node<'_>) -> Vec<String> {
    let has_rest = named_children(pattern)
        .iter()
        .any(|child| child.kind() == "rest_pattern");
    named_children(pattern)
        .into_iter()
        .filter(|child| !has_rest || !is_discarded_pair(parsed, *child))
        .filter_map(|child| child_key(parsed, child))
        .collect()
}
pub(crate) fn is_discarded_pair(parsed: &ParsedFile, child: Node<'_>) -> bool {
    child.kind() == "pair_pattern"
        && child
            .child_by_field_name("value")
            .is_some_and(|value| value.kind() == "identifier" && parsed.node_text(value).starts_with('_'))
}
