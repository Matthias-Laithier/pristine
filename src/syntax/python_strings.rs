use tree_sitter::Node;

use super::{ParsedFile, named_children, node_text};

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
    named_children(node)
        .into_iter()
        .filter_map(|child| child.child_by_field_name("expression"))
        .collect()
}

fn has_interpolation(node: Node<'_>) -> bool {
    match node.kind() {
        "concatenated_string" => {
            let mut cursor = node.walk();
            node.named_children(&mut cursor).any(has_interpolation)
        }
        "string" => {
            if node.named_child_count() == 0 {
                return false;
            }
            let mut cursor = node.walk();
            node.named_children(&mut cursor)
                .any(|child| child.child_by_field_name("expression").is_some())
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
    let function = node.child_by_field_name("function")?;
    let arguments = node.child_by_field_name("arguments")?;
    let attribute = function.child_by_field_name("attribute")?;
    if node_text(text, attribute) != FORMAT_METHOD {
        return None;
    }
    let receiver = function.child_by_field_name("object")?;
    if !STRING_KINDS.contains(&receiver.kind()) {
        return None;
    }
    let values = named_children(arguments)
        .into_iter()
        .map(|argument| argument.child_by_field_name("value").unwrap_or(argument))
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
    let operator = node.child_by_field_name("operator").map(|found| node_text(text, found));
    if operator == Some("%") {
        let left = node.child_by_field_name("left")?;
        let right = node.child_by_field_name("right")?;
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
    let mut parts = Vec::new();
    let mut current = node;
    while current.kind() == "binary_operator" {
        let Some(left) = current.child_by_field_name("left") else {
            break;
        };
        let Some(right) = current.child_by_field_name("right") else {
            break;
        };
        let operator = current
            .child_by_field_name("operator")
            .map(|found| node_text(text, found));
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
        "dictionary" => named_children(node)
            .into_iter()
            .map(|pair| pair.child_by_field_name("value").unwrap_or(pair))
            .collect(),
        _ => vec![node],
    }
}

impl ParsedFile {
    pub fn built_string<'a>(&'a self, node: Node<'a>) -> Option<BuiltString<'a>> {
        built_string(&self.text, node)
    }
}
