use std::borrow::Cow;

use tree_sitter::Node;

use crate::syntax::{COMMENT_KINDS, ParsedFile};

pub fn unwrap_parens(mut node: Node<'_>) -> Node<'_> {
    while node.kind() == "parenthesized_expression" {
        let mut cursor = node.walk();
        let Some(inner) = node
            .named_children(&mut cursor)
            .find(|child| !COMMENT_KINDS.contains(&child.kind()))
        else {
            break;
        };
        node = inner;
    }
    node
}

fn path_segments(parsed: &ParsedFile, node: Node<'_>) -> String {
    match node.kind() {
        "generic_function" | "generic_type" | "generic_type_with_turbofish" => node
            .child_by_field_name("function")
            .or_else(|| node.child_by_field_name("type"))
            .map(|inner| path_segments(parsed, inner))
            .unwrap_or_default(),
        "scoped_identifier" | "scoped_type_identifier" => {
            let path = node
                .child_by_field_name("path")
                .map(|inner| path_segments(parsed, inner))
                .unwrap_or_default();
            let name = parsed.compact_text(node.child_by_field_name("name"));
            if path.is_empty() {
                name.into_owned()
            } else {
                format!("{path}::{name}")
            }
        }
        _ => parsed.compact_text(Some(node)).into_owned(),
    }
}

pub fn call_function_node(call: Node<'_>) -> Option<Node<'_>> {
    let mut function = call.child_by_field_name("function")?;
    while function.kind() == "generic_function" {
        function = function.child_by_field_name("function")?;
    }
    Some(function)
}

pub fn function_path_cow<'a>(parsed: &'a ParsedFile, function: Node<'_>) -> Option<(Cow<'a, str>, bool)> {
    if function.kind() == "field_expression" {
        return None;
    }
    if function.kind() == "identifier" {
        let text = parsed.node_text(function);
        return (!text.is_empty()).then_some((Cow::Borrowed(text), false));
    }
    if function.kind() == "scoped_identifier" {
        let text = parsed.node_text(function);
        if !text.contains('<') && !text.contains('/') && !text.as_bytes().iter().any(u8::is_ascii_whitespace) {
            let is_absolute = text.starts_with("::");
            let normalized = text.trim_start_matches("::");
            return (!normalized.is_empty()).then_some((Cow::Borrowed(normalized), is_absolute));
        }
    }
    let raw = path_segments(parsed, function);
    if raw.is_empty() {
        return None;
    }
    let is_absolute = parsed.node_text(function).starts_with("::");
    let normalized = if raw.starts_with("::") {
        raw.trim_start_matches("::").to_string()
    } else {
        raw
    };
    (!normalized.is_empty()).then_some((Cow::Owned(normalized), is_absolute))
}

pub fn call_path_cow<'a>(parsed: &'a ParsedFile, call: Node<'_>) -> Option<(Cow<'a, str>, bool)> {
    let function = call_function_node(call)?;
    function_path_cow(parsed, function)
}

pub fn method_call<'a, 'tree>(parsed: &'a ParsedFile, call: Node<'tree>) -> Option<(Node<'tree>, &'a str)> {
    if call.kind() != "call_expression" {
        return None;
    }
    let function = call_function_node(call)?;
    if function.kind() != "field_expression" {
        return None;
    }
    let receiver = function.child_by_field_name("value")?;
    let method = parsed.text_of(function.child_by_field_name("field"))?;
    Some((receiver, method))
}

pub fn root_call(mut node: Node<'_>) -> Option<Node<'_>> {
    loop {
        node = unwrap_parens(node);
        if matches!(
            node.kind(),
            "await_expression" | "try_expression" | "reference_expression"
        ) {
            node = node.named_child(0)?;
            continue;
        }
        if node.kind() != "call_expression" {
            return None;
        }
        let function = call_function_node(node)?;
        if function.kind() != "field_expression" {
            return Some(node);
        }
        node = function.child_by_field_name("value")?;
    }
}

pub fn nth_argument(call: Node<'_>, index: usize) -> Option<Node<'_>> {
    let arguments = call.child_by_field_name("arguments")?;
    let mut cursor = arguments.walk();
    arguments
        .named_children(&mut cursor)
        .filter(|child| !COMMENT_KINDS.contains(&child.kind()))
        .nth(index)
        .map(unwrap_parens)
}

pub fn single_argument(call: Node<'_>) -> Option<Node<'_>> {
    let arguments = call.child_by_field_name("arguments")?;
    let mut cursor = arguments.walk();
    let mut iter = arguments
        .named_children(&mut cursor)
        .filter(|child| !COMMENT_KINDS.contains(&child.kind()));
    let first = iter.next()?;
    iter.next().is_none().then(|| unwrap_parens(first))
}

fn next_chain_call<'a, 'tree>(parsed: &'a ParsedFile, current: Node<'tree>) -> Option<(Node<'tree>, Option<&'a str>)> {
    let parent = current.parent()?;
    if matches!(
        parent.kind(),
        "parenthesized_expression" | "try_expression" | "await_expression"
    ) {
        return Some((parent, None));
    }
    if parent.kind() != "field_expression" || parent.child_by_field_name("value") != Some(current) {
        return None;
    }
    let mut func = parent;
    while let Some(outer) = func.parent().filter(|node| node.kind() == "generic_function") {
        func = outer;
    }
    let call = func.parent()?;
    if call.kind() != "call_expression" || call.child_by_field_name("function") != Some(func) {
        return None;
    }
    Some((call, parsed.text_of(parent.child_by_field_name("field"))))
}

pub fn chain_methods<'a, 'tree>(parsed: &'a ParsedFile, mut current: Node<'tree>) -> (Node<'tree>, Vec<&'a str>) {
    let mut methods = Vec::new();
    while let Some((next, method)) = next_chain_call(parsed, current) {
        if let Some(name) = method {
            methods.push(name);
        }
        current = next;
    }
    (current, methods)
}

pub fn is_wildcard_let_value(parsed: &ParsedFile, expr: Node<'_>) -> bool {
    let Some(parent) = expr.parent() else {
        return false;
    };
    parent.kind() == "let_declaration"
        && parent.child_by_field_name("value") == Some(expr)
        && parsed.text_of(parent.child_by_field_name("pattern")) == Some("_")
}
