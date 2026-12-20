use tree_sitter::Node;

use super::text_of;

pub(super) fn push_raw_leaf(kind: &str, text: &str, node: Node<'_>, out: &mut String) {
    out.push('(');
    out.push_str(kind);
    out.push(':');
    out.push_str(text_of(text, node));
    out.push(')');
}

pub(super) fn has_interpolation(node: Node<'_>) -> bool {
    if node.named_child_count() == 0 {
        return false;
    }
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .any(|child| matches!(child.kind(), "interpolation" | "format_expression"))
}

pub(super) fn push_string(text: &str, node: Node<'_>, out: &mut String) {
    let raw = text_of(text, node);
    let Some(quote_at) = raw.find(['\'', '"']) else {
        push_raw_leaf("string", text, node, out);
        return;
    };
    let bytes = raw.as_bytes();
    let quote = bytes[quote_at];
    let delimiter = if bytes.get(quote_at + 1..quote_at + 3) == Some(&[quote, quote]) {
        3
    } else {
        1
    };
    let content = raw
        .get(quote_at + delimiter..raw.len().saturating_sub(delimiter))
        .unwrap_or("");
    let marker = if bytes[..quote_at].iter().any(|b| matches!(b, b'b' | b'B')) {
        "b"
    } else {
        ""
    };
    out.push_str("(string:");
    out.push_str(marker);
    out.push(':');
    out.push_str(content);
    out.push(')');
}

pub fn push_string_token(text: &str, node: Node<'_>, out: &mut String) -> bool {
    if has_interpolation(node) {
        return false;
    }
    out.clear();
    push_string(text, node, out);
    true
}
