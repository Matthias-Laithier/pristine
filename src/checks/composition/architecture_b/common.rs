use std::path::Path;

use tree_sitter::Node;

use crate::files::{PYTEST_CONFTEST, TEST_FILE_NAME, holds_test_material, is_test_path};
use crate::imports::paths::{join, normpath};
use crate::syntax::node_text;

pub(crate) use crate::syntax::{children_by_field as field_children, named_children};

const DECLARATION_SUFFIXES: &[&str] = &[".d.ts", ".d.mts", ".d.cts"];

static COMMENTS_OR_STRINGS: std::sync::LazyLock<Option<regex::Regex>> = std::sync::LazyLock::new(|| {
    regex::RegexBuilder::new(r#""(?:\\.|[^"\\\n])*"|'(?:\\.|[^'\\\n])*'|`(?:\\.|[^`\\])*`|(//[^\n]*|/\*[\s\S]*?\*/)"#)
        .build()
        .ok()
});

pub(crate) fn absolute_path(current: &str, path: &str) -> String {
    if path.starts_with('/') {
        normpath(path)
    } else {
        normpath(&join(current, path))
    }
}

pub(crate) fn production_text_at(current: &str, path: &str) -> Option<String> {
    let text = crate::checks::core::clones_and_types::io::source::read_text_at(&absolute_path(current, path))?;
    (!crate::files::classification::is_generated(&text)).then_some(text)
}

pub(crate) fn ends_with_ignore_ascii_case(text: &str, suffix: &str) -> bool {
    text.len() >= suffix.len() && text.as_bytes()[text.len() - suffix.len()..].eq_ignore_ascii_case(suffix.as_bytes())
}

pub(crate) fn is_declaration_name(name: &str) -> bool {
    DECLARATION_SUFFIXES
        .iter()
        .any(|suffix| ends_with_ignore_ascii_case(name, suffix))
}

pub(crate) fn is_test_str(path: &str) -> bool {
    let slash = path.rfind('/');
    if path.contains("//") || slash.is_some_and(|index| index + 1 == path.len()) {
        return is_test_path(Path::new(path));
    }
    if let Some(slash) = slash.filter(|index| *index > 0)
        && path[..slash]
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
    let Some(pattern) = COMMENTS_OR_STRINGS.as_ref() else {
        return text.to_string();
    };
    pattern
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

pub(crate) fn python_string_value(text: &str, node: Node<'_>) -> Option<String> {
    match node.kind() {
        "concatenated_string" => {
            let mut value = String::new();
            for part in named_children(node) {
                value.push_str(&python_string_value(text, part)?);
            }
            Some(value)
        }
        "string" => string_value(text, node),
        _ => None,
    }
}

fn string_value(text: &str, node: Node<'_>) -> Option<String> {
    if named_children(node).iter().any(|child| child.kind() == "interpolation") {
        return None;
    }
    let raw = node_text(text, node);
    let quote_index = raw.find(['\'', '"'])?;
    let (prefix, rest) = raw.split_at(quote_index);
    if prefix.bytes().any(|byte| matches!(byte, b'b' | b'B' | b'f' | b'F')) {
        return None;
    }
    let quote = *rest.as_bytes().first()?;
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
    let mut output = String::with_capacity(content.len());
    let mut cursor = 0usize;
    while cursor < content.len() {
        if content.as_bytes()[cursor] != b'\\' {
            push_char(content, &mut cursor, &mut output);
            continue;
        }
        cursor += 1;
        let Some(&escaped) = content.as_bytes().get(cursor) else {
            output.push('\\');
            break;
        };
        cursor += 1;
        push_escape(content, &mut cursor, escaped, &mut output);
    }
    output
}

fn push_char(content: &str, cursor: &mut usize, output: &mut String) {
    let Some(character) = content[*cursor..].chars().next() else {
        return;
    };
    output.push(character);
    *cursor += character.len_utf8();
}

fn push_escape(content: &str, cursor: &mut usize, escaped: u8, output: &mut String) {
    match escaped {
        b'\n' => {}
        b'\\' | b'\'' | b'"' => output.push(char::from(escaped)),
        b'a' => output.push('\x07'),
        b'b' => output.push('\x08'),
        b'f' => output.push('\x0c'),
        b'n' => output.push('\n'),
        b'r' => output.push('\r'),
        b't' => output.push('\t'),
        b'v' => output.push('\x0b'),
        b'x' => push_hex_escape(content, cursor, 2, escaped, output),
        b'u' => push_hex_escape(content, cursor, 4, escaped, output),
        b'U' => push_hex_escape(content, cursor, 8, escaped, output),
        b'0'..=b'7' => push_octal_escape(content, cursor, escaped, output),
        other => output.extend(['\\', char::from(other)]),
    }
}

fn push_octal_escape(content: &str, cursor: &mut usize, escaped: u8, output: &mut String) {
    let mut value = u32::from(escaped - b'0');
    for _ in 0..2 {
        let Some(next @ b'0'..=b'7') = content.as_bytes().get(*cursor).copied() else {
            break;
        };
        value = value * 8 + u32::from(next - b'0');
        *cursor += 1;
    }
    output.push(char::from_u32(value).unwrap_or('\u{fffd}'));
}

fn push_hex_escape(content: &str, cursor: &mut usize, digits: usize, escaped: u8, output: &mut String) {
    let end = (*cursor + digits).min(content.len());
    let valid = end == *cursor + digits && content.as_bytes()[*cursor..end].iter().all(u8::is_ascii_hexdigit);
    if !valid {
        output.extend(['\\', char::from(escaped)]);
        return;
    }
    let value = u32::from_str_radix(&content[*cursor..end], 16).unwrap_or(0);
    output.push(char::from_u32(value).unwrap_or('\u{fffd}'));
    *cursor = end;
}
