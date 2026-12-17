//! Shared syntax helpers for the architecture checks.

use tree_sitter::Node;

use crate::syntax::node_text;

/// `ast_names.dotted_name`: an identifier or an attribute chain rooted at an
/// identifier, rendered as `a.b.c`.
pub fn dotted_name(text: &str, node: Node<'_>) -> Option<String> {
    match node.kind() {
        "identifier" => Some(node_text(text, node).to_string()),
        "attribute" => {
            let object = node.child_by_field_name("object")?;
            let attribute = node.child_by_field_name("attribute")?;
            Some(format!("{}.{}", dotted_name(text, object)?, node_text(text, attribute)))
        }
        _ => None,
    }
}

/// Decoded value of a plain Python string literal, or `None` for f-strings,
/// bytes, and interpolated strings.
pub fn python_string_value(text: &str, node: Node<'_>) -> Option<String> {
    if node.kind() != "string" {
        return None;
    }
    let mut cursor = node.walk();
    if node
        .named_children(&mut cursor)
        .any(|child| child.kind() == "interpolation")
    {
        return None;
    }
    let raw = node_text(text, node);
    let quote_index = raw.find(['\'', '"'])?;
    if raw[..quote_index]
        .bytes()
        .any(|byte| matches!(byte, b'b' | b'f' | b'B' | b'F'))
    {
        return None;
    }
    let quote = raw.as_bytes()[quote_index];
    let rest = &raw[quote_index..];
    let triple =
        rest.len() >= 3 && rest.as_bytes()[0] == quote && rest.as_bytes()[1] == quote && rest.as_bytes()[2] == quote;
    let delimiter = if triple { 3 } else { 1 };
    if rest.len() < delimiter * 2 {
        return None;
    }
    let end = rest.len() - delimiter;
    Some(unescape_python_string(&rest[delimiter..end]))
}

fn unescape_python_string(content: &str) -> String {
    if !content.contains('\\') {
        return content.to_string();
    }
    let mut out = String::with_capacity(content.len());
    let mut chars = content.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        let Some(escaped) = chars.next() else {
            out.push('\\');
            break;
        };
        match escaped {
            'n' => out.push('\n'),
            't' => out.push('\t'),
            'r' => out.push('\r'),
            '\\' => out.push('\\'),
            '\'' => out.push('\''),
            '"' => out.push('"'),
            '\n' => {}
            other => {
                out.push('\\');
                out.push(other);
            }
        }
    }
    out
}

/// Approximates `unicodedata.normalize("NFKC", text)` for the ASCII
/// identifiers the checks look for: fullwidth forms fold to ASCII while other
/// characters are preserved.
pub fn nfkc_ascii(text: &str) -> std::borrow::Cow<'_, str> {
    if text.is_ascii() {
        return std::borrow::Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\u{FF01}'..='\u{FF5E}' => {
                out.push(char::from_u32(ch as u32 - 0xFEE0).unwrap_or(ch));
            }
            _ => out.push(ch),
        }
    }
    std::borrow::Cow::Owned(out)
}
