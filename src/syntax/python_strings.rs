use tree_sitter::Node;

use super::fields::{child_by_field_id, field_ids};
use super::{Language, ParsedFile, named_children, node_text};

pub const STRING_KINDS: &[&str] = &["string", "concatenated_string"];
pub const FORMAT_METHOD: &str = "format";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltString<'a> {
    pub method: &'static str,
    pub template: Node<'a>,
    pub values: Vec<Node<'a>>,
}

pub fn built_string<'a>(text: &str, node: Node<'a>) -> Option<BuiltString<'a>> {
    match node.kind() {
        "string" | "concatenated_string" => interpolated_string(node),
        "call" => format_call(text, node),
        "binary_operator" => operator_string(text, node),
        _ => None,
    }
}

pub fn interpolations<'a>(node: Node<'a>) -> Vec<Node<'a>> {
    if node.kind() == "concatenated_string" {
        return named_children(node).into_iter().flat_map(interpolations).collect();
    }
    if node.kind() != "string" || node.named_child_count() == 0 {
        return Vec::new();
    }
    let expression = field_ids(Language::Python).expression;
    named_children(node)
        .into_iter()
        .filter_map(|child| child_by_field_id(child, expression))
        .collect()
}

fn any_named_child(node: Node<'_>, mut predicate: impl FnMut(Node<'_>) -> bool) -> bool {
    let mut cursor = node.walk();
    if !cursor.goto_first_child() {
        return false;
    }
    loop {
        let child = cursor.node();
        if child.is_named() && predicate(child) {
            return true;
        }
        if !cursor.goto_next_sibling() {
            return false;
        }
    }
}

fn has_interpolation(node: Node<'_>) -> bool {
    match node.kind() {
        "concatenated_string" => any_named_child(node, has_interpolation),
        "string" if node.named_child_count() > 0 => {
            let expression = field_ids(Language::Python).expression;
            any_named_child(node, |child| child_by_field_id(child, expression).is_some())
        }
        _ => false,
    }
}

pub fn is_constant_string(node: Node<'_>) -> bool {
    STRING_KINDS.contains(&node.kind()) && !has_interpolation(node)
}

pub fn interpolated_string<'a>(node: Node<'a>) -> Option<BuiltString<'a>> {
    let values = interpolations(node);
    (!values.is_empty()).then_some(BuiltString {
        method: "an f-string",
        template: node,
        values,
    })
}

pub fn format_call<'a>(text: &str, node: Node<'a>) -> Option<BuiltString<'a>> {
    let fields = field_ids(Language::Python);
    let function = child_by_field_id(node, fields.function)?;
    let arguments = child_by_field_id(node, fields.arguments)?;
    let attribute = child_by_field_id(function, fields.attribute)?;
    if node_text(text, attribute) != FORMAT_METHOD {
        return None;
    }
    let receiver = child_by_field_id(function, fields.object)?;
    if !STRING_KINDS.contains(&receiver.kind()) {
        return None;
    }
    let values = named_children(arguments)
        .into_iter()
        .map(|argument| child_by_field_id(argument, fields.value).unwrap_or(argument))
        .collect();
    Some(BuiltString {
        method: "str.format",
        template: receiver,
        values,
    })
}

fn concatenation_values<'a>(pieces: &[Node<'a>]) -> Option<Vec<Node<'a>>> {
    let mut has_string = false;
    let mut all_constant = true;
    let mut values = Vec::new();
    for &piece in pieces {
        if !STRING_KINDS.contains(&piece.kind()) {
            all_constant = false;
            values.push(piece);
            continue;
        }
        has_string = true;
        let inner = interpolations(piece);
        all_constant &= inner.is_empty();
        if inner.is_empty() {
            values.push(piece);
        } else {
            values.extend(inner);
        }
    }
    (!all_constant && has_string).then_some(values)
}

pub fn operator_string<'a>(text: &str, node: Node<'a>) -> Option<BuiltString<'a>> {
    let fields = field_ids(Language::Python);
    let operator = child_by_field_id(node, fields.operator).map(|found| node_text(text, found));
    if operator == Some("%") {
        let left = child_by_field_id(node, fields.left)?;
        let right = child_by_field_id(node, fields.right)?;
        if !STRING_KINDS.contains(&left.kind()) {
            return None;
        }
        return Some(BuiltString {
            method: "%-formatting",
            template: left,
            values: formatted_values(right),
        });
    }
    if operator != Some("+") {
        return None;
    }
    let pieces = operands(text, node);
    let values = concatenation_values(&pieces)?;
    Some(BuiltString {
        method: "string concatenation",
        template: pieces[0],
        values,
    })
}

pub fn operands<'a>(text: &str, node: Node<'a>) -> Vec<Node<'a>> {
    let fields = field_ids(Language::Python);
    let mut parts = Vec::new();
    let mut current = node;
    while current.kind() == "binary_operator" {
        let Some(left) = child_by_field_id(current, fields.left) else {
            break;
        };
        let Some(right) = child_by_field_id(current, fields.right) else {
            break;
        };
        let operator = child_by_field_id(current, fields.operator).map(|found| node_text(text, found));
        if operator != Some("+") {
            break;
        }
        parts.push(right);
        current = left;
    }
    parts.push(current);
    parts.reverse();
    parts
}

pub fn formatted_values<'a>(node: Node<'a>) -> Vec<Node<'a>> {
    match node.kind() {
        "tuple" => named_children(node),
        "dictionary" => {
            let value = field_ids(Language::Python).value;
            named_children(node)
                .into_iter()
                .map(|pair| child_by_field_id(pair, value).unwrap_or(pair))
                .collect()
        }
        _ => vec![node],
    }
}

impl ParsedFile {
    pub fn built_string<'a>(&'a self, node: Node<'a>) -> Option<BuiltString<'a>> {
        built_string(&self.text, node)
    }
}
