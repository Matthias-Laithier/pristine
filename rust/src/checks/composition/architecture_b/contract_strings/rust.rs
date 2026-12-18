use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::Node;

use super::literals::{EVENT_VALUE_PATTERN, HitIndices, ROUTE_VALUE_PATTERN, record_hit};
use crate::reports::outcomes::ContractHit;
use crate::syntax::{Language, line_of, named_children, node_text, parse_tree};

static ROUTE_VALUE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(&format!(r"\A(?:{})\z", ROUTE_VALUE_PATTERN)).ok());
static EVENT_VALUE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(&format!(r"\A(?:{})\z", EVENT_VALUE_PATTERN)).ok());

pub(super) fn extract(text: &str) -> Vec<ContractHit> {
    if !has_marker(text) {
        return Vec::new();
    }
    let Some(tree) = parse_tree(Language::Rust, text.as_bytes()) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    let mut indices = HitIndices::default();
    collect(tree.root_node(), text, &mut found, &mut indices);
    found
}

fn has_marker(text: &str) -> bool {
    text.contains("/api/")
        || text.contains("/v")
        || ["emit", "publish", "subscribe"].iter().any(|name| text.contains(*name))
}

fn collect<'a>(node: Node<'_>, text: &'a str, found: &mut Vec<ContractHit>, indices: &mut HitIndices<'a>) {
    if is_test_scope(text, node) {
        return;
    }
    if matches!(node.kind(), "string_literal" | "raw_string_literal") {
        collect_literal(node, text, found, indices);
    }
    for child in named_children(node) {
        collect(child, text, found, indices);
    }
}

fn collect_literal<'a>(node: Node<'_>, text: &'a str, found: &mut Vec<ContractHit>, indices: &mut HitIndices<'a>) {
    let Some(value) = string_value(text, node) else {
        return;
    };
    let Some((kind, line)) = contract_context(text, node) else {
        return;
    };
    if valid_value(kind, value) {
        record_hit(found, indices, kind, value, line);
    }
}

fn string_value<'a>(text: &'a str, node: Node<'_>) -> Option<&'a str> {
    let children = named_children(node);
    let [content] = children.as_slice() else {
        return None;
    };
    (content.kind() == "string_content").then(|| node_text(text, *content))
}

fn contract_context(text: &str, literal: Node<'_>) -> Option<(&'static str, usize)> {
    match literal.parent()?.kind() {
        "arguments" => call_context(text, literal),
        "token_tree" => attribute_context(text, literal),
        _ => None,
    }
}

fn call_context(text: &str, literal: Node<'_>) -> Option<(&'static str, usize)> {
    let arguments = literal.parent().filter(|node| node.kind() == "arguments")?;
    if named_children(arguments).first().copied() != Some(literal) {
        return None;
    }
    let call = arguments.parent().filter(|node| node.kind() == "call_expression")?;
    let function = call.child_by_field_name("function")?;
    let kind = match callee_name(text, function) {
        "get" | "post" | "put" | "patch" | "delete" | "route" | "fetch" => "route",
        "emit" | "publish" | "subscribe" => "event",
        _ => return None,
    };
    Some((kind, line_of(call)))
}

fn attribute_context(text: &str, literal: Node<'_>) -> Option<(&'static str, usize)> {
    let tree = literal.parent().filter(|node| node.kind() == "token_tree")?;
    if named_children(tree).first().copied() != Some(literal) {
        return None;
    }
    let attribute = tree.parent().filter(|node| node.kind() == "attribute")?;
    let name = named_children(attribute).first().copied()?;
    if !matches!(
        callee_name(text, name),
        "get" | "post" | "put" | "patch" | "delete" | "route"
    ) {
        return None;
    }
    Some(("route", line_of(attribute.parent()?)))
}

fn callee_name<'a>(text: &'a str, node: Node<'_>) -> &'a str {
    let named = match node.kind() {
        "field_expression" => node.child_by_field_name("field"),
        "scoped_identifier" => node.child_by_field_name("name"),
        _ => Some(node),
    };
    named.map_or("", |found| node_text(text, found))
}

fn valid_value(kind: &str, value: &str) -> bool {
    let pattern = match kind {
        "route" => &ROUTE_VALUE,
        "event" => &EVENT_VALUE,
        _ => return false,
    };
    pattern.as_ref().is_some_and(|regex| regex.is_match(value))
}

fn is_test_scope(text: &str, node: Node<'_>) -> bool {
    if is_test_module(text, node) {
        return true;
    }
    if has_test_attributes(text, node) {
        return true;
    }
    named_children(node)
        .into_iter()
        .any(|child| child.kind() == "inner_attribute_item" && is_test_attribute(text, child))
}

fn has_test_attributes(text: &str, node: Node<'_>) -> bool {
    if node
        .child_by_field_name("attributes")
        .is_some_and(|attributes| is_test_attribute(text, attributes))
    {
        return true;
    }
    let mut sibling = node.prev_named_sibling();
    while let Some(current) = sibling {
        if current.kind() != "attribute_item" {
            break;
        }
        if is_test_attribute(text, current) {
            return true;
        }
        sibling = current.prev_named_sibling();
    }
    false
}

fn is_test_module(text: &str, node: Node<'_>) -> bool {
    node.kind() == "mod_item"
        && node
            .child_by_field_name("name")
            .is_some_and(|name| matches!(node_text(text, name), "test" | "tests"))
}

fn is_test_attribute(text: &str, node: Node<'_>) -> bool {
    let compact: String = node_text(text, node)
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect();
    [
        "#[cfg(test)]",
        "#![cfg(test)]",
        "#[test]",
        "#[cfg(all(test",
        "#![cfg(all(test",
        "#[cfg(any(test",
        "#![cfg(any(test",
    ]
    .into_iter()
    .any(|marker| compact.contains(marker))
}
