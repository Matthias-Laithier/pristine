use tree_sitter::Node;

use super::COMMENT_KIND;
use super::{has_token, is_async_definition, text_of};

const RAW_NAME_KINDS: &[&str] = &["dotted_name", "aliased_import", "relative_import", "wildcard_import"];

pub enum DumpAction<'a> {
    Node(Node<'a>),
    Token(String),
    Close,
}

pub fn dump_statements(text: &str, statements: &[Node<'_>]) -> String {
    let mut out = String::new();
    for (index, statement) in statements.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        dump_node(text, *statement, &mut out);
    }
    out
}

pub fn dump_node(text: &str, root: Node<'_>, out: &mut String) {
    let mut stack: Vec<DumpAction<'_>> = vec![DumpAction::Node(root)];
    while let Some(action) = stack.pop() {
        match action {
            DumpAction::Token(token) => {
                out.push(' ');
                out.push_str(&token);
            }
            DumpAction::Close => out.push(')'),
            DumpAction::Node(node) => dump_step(text, node, out, &mut stack),
        }
    }
}

fn dump_step<'a>(text: &str, node: Node<'a>, out: &mut String, stack: &mut Vec<DumpAction<'a>>) {
    match node.kind() {
        COMMENT_KIND => {}
        "parenthesized_expression" => match node.named_child(0) {
            Some(inner) => stack.push(DumpAction::Node(inner)),
            None => out.push_str("()"),
        },
        "identifier" => push_raw_leaf("id", text, node, out),
        "attribute" => {
            if !push_attribute(text, node, out, stack) {
                push_branch(text, node, out, stack);
            }
        }
        "keyword_argument" => {
            if !push_keyword_argument(text, node, out, stack) {
                push_branch(text, node, out, stack);
            }
        }
        kind if RAW_NAME_KINDS.contains(&kind) => push_raw_leaf(kind, text, node, out),
        "string" if !has_interpolation(node) => push_string(text, node, out),
        _ => push_branch(text, node, out, stack),
    }
}

fn push_raw_leaf(kind: &str, text: &str, node: Node<'_>, out: &mut String) {
    out.push('(');
    out.push_str(kind);
    out.push(':');
    out.push_str(text_of(text, node));
    out.push(')');
}

fn push_attribute<'a>(text: &str, node: Node<'a>, out: &mut String, stack: &mut Vec<DumpAction<'a>>) -> bool {
    let (Some(object), Some(name)) = (
        node.child_by_field_name("object"),
        node.child_by_field_name("attribute"),
    ) else {
        return false;
    };
    out.push_str("(attribute");
    stack.push(DumpAction::Close);
    stack.push(DumpAction::Token(format!("attr:{}", text_of(text, name))));
    stack.push(DumpAction::Node(object));
    true
}

fn push_keyword_argument<'a>(text: &str, node: Node<'a>, out: &mut String, stack: &mut Vec<DumpAction<'a>>) -> bool {
    let (Some(name), Some(value)) = (node.child_by_field_name("name"), node.child_by_field_name("value")) else {
        return false;
    };
    out.push_str("(keyword_argument");
    stack.push(DumpAction::Close);
    stack.push(DumpAction::Node(value));
    stack.push(DumpAction::Token(format!("name:{}", text_of(text, name))));
    true
}

fn push_branch<'a>(text: &str, node: Node<'a>, out: &mut String, stack: &mut Vec<DumpAction<'a>>) {
    let kind = node.kind();
    let marker = marker_token(node, kind);
    stack.push(DumpAction::Close);
    let actions_start = stack.len();
    push_children(text, node, stack);
    if stack.len() == actions_start && marker.is_none() {
        stack.pop();
        push_raw_leaf(kind, text, node, out);
        return;
    }
    out.push('(');
    out.push_str(kind);
    if let Some(marker) = marker {
        stack.push(DumpAction::Token(marker.to_string()));
    }
}

fn push_children<'a>(text: &str, node: Node<'a>, stack: &mut Vec<DumpAction<'a>>) {
    for index in (0..node.child_count()).rev() {
        let Some(child) = node.child(index) else {
            continue;
        };
        if matches!(child.kind(), COMMENT_KIND | ";") {
            continue;
        }
        if child.is_named() {
            stack.push(DumpAction::Node(child));
        } else if node.field_name_for_child(index).is_some() {
            stack.push(DumpAction::Token(format!("op:{}", text_of(text, child))));
        }
    }
}

fn marker_token(node: Node<'_>, kind: &str) -> Option<&'static str> {
    if kind == "yield" && has_token(node, "from") {
        return Some("from");
    }
    if matches!(
        kind,
        "function_definition" | "for_statement" | "with_statement" | "for_in_clause"
    ) && is_async_definition(node)
    {
        return Some("async");
    }
    None
}

fn has_interpolation(node: Node<'_>) -> bool {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .any(|child| matches!(child.kind(), "interpolation" | "format_expression"))
}

fn push_string(text: &str, node: Node<'_>, out: &mut String) {
    match string_token(text, node) {
        Some(token) => out.push_str(&token),
        None => push_formatted_string(text, node, out),
    }
}

fn push_formatted_string(text: &str, node: Node<'_>, out: &mut String) {
    out.push('(');
    out.push_str(node.kind());
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        dump_node(text, child, out);
    }
    out.push(')');
}

pub fn string_token(text: &str, node: Node<'_>) -> Option<String> {
    if has_interpolation(node) {
        return None;
    }
    let raw = text_of(text, node);
    let Some(quote_at) = raw.find(['\'', '"']) else {
        return Some(format!("(string:{raw})"));
    };
    let quote = raw.as_bytes()[quote_at];
    let triple = raw.as_bytes().get(quote_at + 1) == Some(&quote) && raw.as_bytes().get(quote_at + 2) == Some(&quote);
    let delimiter = if triple { 3 } else { 1 };
    let prefix = raw[..quote_at].to_ascii_lowercase();
    let end = raw.len().saturating_sub(delimiter);
    let content = if end > quote_at + delimiter {
        &raw[quote_at + delimiter..end]
    } else {
        ""
    };
    let marker = if prefix.contains('b') { "b" } else { "" };
    Some(format!("(string:{marker}:{content})"))
}
