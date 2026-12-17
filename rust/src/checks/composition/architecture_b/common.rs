use std::path::Path;

use tree_sitter::Node;

use crate::files::{PYTEST_CONFTEST, TEST_FILE_NAME, holds_test_material, is_test_path};
use crate::imports::paths::{join, normpath};
use crate::syntax::node_text;

pub(crate) fn named_children<'a>(node: Node<'a>) -> Vec<Node<'a>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).collect()
}

pub(crate) fn field_children<'a>(node: Node<'a>, field: &str) -> Vec<Node<'a>> {
    let mut cursor = node.walk();
    node.children_by_field_name(field, &mut cursor).collect()
}

pub(crate) fn absolute_path(current: &str, path: &str) -> String {
    if path.starts_with('/') {
        normpath(path)
    } else {
        normpath(&join(current, path))
    }
}

pub(crate) fn read_text_at(current: &str, path: &str) -> Option<String> {
    crate::imports::edges::read_source_text(&absolute_path(current, path))
}

pub(crate) fn is_test_str(path: &str) -> bool {
    let slash = path.rfind('/');
    if path.contains("//") || slash.is_some_and(|index| index + 1 == path.len()) {
        return is_test_path(Path::new(path));
    }
    if slash.is_some_and(|index| index > 0)
        && path[..slash.unwrap_or(0)]
            .split('/')
            .any(|part| !part.is_empty() && part != "." && holds_test_material(part))
    {
        return true;
    }
    let name = slash.map_or(path, |index| &path[index + 1..]);
    name == PYTEST_CONFTEST || ((name.contains("test") || name.contains(".spec.")) && TEST_FILE_NAME.is_match(name))
}

pub(crate) fn strip_js_comments(text: &str) -> String {
    if !text.contains("//") && !text.contains("/*") {
        return text.to_string();
    }
    static COMMENTS_OR_STRINGS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::RegexBuilder::new(
            r#""(?:\\.|[^"\\\n])*"|'(?:\\.|[^'\\\n])*'|`(?:\\.|[^`\\])*`|(//[^\n]*|/\*[\s\S]*?\*/)"#,
        )
        .build()
        .expect("valid JavaScript comment regex")
    });
    COMMENTS_OR_STRINGS
        .replace_all(text, |captures: &regex::Captures<'_>| {
            let Some(comment) = captures.get(1) else {
                return captures[0].to_string();
            };
            let value = comment.as_str();
            if value.contains('\n') {
                "\n".repeat(value.matches('\n').count())
            } else {
                String::new()
            }
        })
        .into_owned()
}

pub(crate) fn dotted_name(text: &str, node: Node<'_>) -> Option<String> {
    let mut parts = Vec::new();
    let mut current = node;
    while current.kind() == "attribute" {
        parts.push(node_text(text, current.child_by_field_name("attribute")?).to_string());
        current = current.child_by_field_name("object")?;
    }
    if current.kind() != "identifier" {
        return None;
    }
    parts.push(node_text(text, current).to_string());
    parts.reverse();
    Some(parts.join("."))
}

pub(crate) fn python_string_value(text: &str, node: Node<'_>) -> Option<String> {
    if node.kind() == "concatenated_string" {
        let mut value = String::new();
        for part in named_children(node) {
            value.push_str(&python_string_value(text, part)?);
        }
        return Some(value);
    }
    if node.kind() != "string" || named_children(node).iter().any(|child| child.kind() == "interpolation") {
        return None;
    }
    let raw = node_text(text, node);
    let quote_index = raw.find(['\'', '"'])?;
    let prefix = &raw[..quote_index];
    if prefix.bytes().any(|byte| matches!(byte, b'b' | b'B' | b'f' | b'F')) {
        return None;
    }
    let quote = raw.as_bytes()[quote_index];
    let rest = &raw[quote_index..];
    let triple = rest.len() >= 3 && rest.as_bytes()[..3] == [quote, quote, quote];
    let delimiter = if triple { 3 } else { 1 };
    if rest.len() < delimiter * 2 || rest.as_bytes()[rest.len() - delimiter..] != vec![quote; delimiter] {
        return None;
    }
    let content = &rest[delimiter..rest.len() - delimiter];
    if prefix.bytes().any(|byte| matches!(byte, b'r' | b'R')) {
        Some(content.to_string())
    } else {
        Some(unescape_python(content))
    }
}

fn unescape_python(content: &str) -> String {
    if !content.contains('\\') {
        return content.to_string();
    }
    let bytes = content.as_bytes();
    let mut output = String::with_capacity(content.len());
    let mut cursor = 0usize;
    while cursor < bytes.len() {
        if bytes[cursor] != b'\\' {
            let ch = content[cursor..].chars().next().expect("valid character boundary");
            output.push(ch);
            cursor += ch.len_utf8();
            continue;
        }
        cursor += 1;
        let Some(&escaped) = bytes.get(cursor) else {
            output.push('\\');
            break;
        };
        cursor += 1;
        match escaped {
            b'\n' => {}
            b'\\' => output.push('\\'),
            b'\'' => output.push('\''),
            b'"' => output.push('"'),
            b'a' => output.push('\x07'),
            b'b' => output.push('\x08'),
            b'f' => output.push('\x0c'),
            b'n' => output.push('\n'),
            b'r' => output.push('\r'),
            b't' => output.push('\t'),
            b'v' => output.push('\x0b'),
            b'x' => push_hex_escape(content, &mut cursor, 2, escaped, &mut output),
            b'u' => push_hex_escape(content, &mut cursor, 4, escaped, &mut output),
            b'U' => push_hex_escape(content, &mut cursor, 8, escaped, &mut output),
            b'0'..=b'7' => {
                let mut value = u32::from(escaped - b'0');
                for _ in 0..2 {
                    let Some(next @ b'0'..=b'7') = bytes.get(cursor).copied() else {
                        break;
                    };
                    value = value * 8 + u32::from(next - b'0');
                    cursor += 1;
                }
                output.push(char::from_u32(value).unwrap_or('\u{fffd}'));
            }
            other => {
                output.push('\\');
                output.push(char::from(other));
            }
        }
    }
    output
}

fn push_hex_escape(content: &str, cursor: &mut usize, digits: usize, escaped: u8, output: &mut String) {
    let bytes = content.as_bytes();
    let end = (*cursor + digits).min(bytes.len());
    let valid = end == *cursor + digits && bytes[*cursor..end].iter().all(u8::is_ascii_hexdigit);
    if !valid {
        output.push('\\');
        output.push(char::from(escaped));
        return;
    }
    let value = u32::from_str_radix(&content[*cursor..end], 16).unwrap_or(0);
    output.push(char::from_u32(value).unwrap_or('\u{fffd}'));
    *cursor = end;
}
