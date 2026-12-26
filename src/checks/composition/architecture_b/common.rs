use std::path::Path;

use tree_sitter::Node;

use crate::files::{PYTEST_CONFTEST, TEST_FILE_NAME, holds_test_material, is_test_path};
use crate::imports::paths::{join, normpath};
use crate::syntax::node_text;

pub(crate) use crate::syntax::{children_by_field as field_children, named_children};

const DECLARATION_SUFFIXES: &[&str] = &[".d.ts", ".d.mts", ".d.cts"];

pub(crate) fn absolute_path(current: &str, path: &str) -> String {
    normpath(&join(if path.starts_with('/') { "" } else { current }, path))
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
        .any(|s| ends_with_ignore_ascii_case(name, s))
}

pub(crate) fn is_test_str(path: &str) -> bool {
    let slash = path.rfind('/');
    if path.contains("//") || slash.is_some_and(|index| index + 1 == path.len()) {
        return is_test_path(Path::new(path));
    }
    let in_test_dir = |i: usize| {
        path[..i]
            .split('/')
            .any(|p| !p.is_empty() && p != "." && holds_test_material(p))
    };
    let name = slash.map_or(path, |index| &path[index + 1..]);
    slash.is_some_and(in_test_dir)
        || name == PYTEST_CONFTEST
        || ((name.contains("test") || name.contains(".spec.")) && TEST_FILE_NAME.is_match(name))
}

fn quoted_step(text: &str, i: usize, byte: u8) -> Option<usize> {
    if byte != b'\\' {
        return Some(1);
    }
    let ch = text[i + 1..].chars().next().filter(|&ch| ch != '\n')?;
    Some(1 + ch.len_utf8())
}

fn scan_js_quoted(text: &str, start: usize, quote: u8, multiline: bool) -> Option<usize> {
    let (bytes, mut i) = (text.as_bytes(), start + 1);
    while let Some(&byte) = bytes.get(i) {
        if byte == quote {
            return Some(i + 1);
        }
        if !multiline && byte == b'\n' {
            return None;
        }
        i += quoted_step(text, i, byte)?;
    }
    None
}

pub(crate) fn scan_js_token(text: &str, i: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let next = bytes.get(i + 1).copied();
    match bytes[i] {
        b'"' | b'\'' => scan_js_quoted(text, i, bytes[i], false),
        b'`' => scan_js_quoted(text, i, b'`', true),
        b'/' if next == Some(b'/') => Some(memchr::memchr(b'\n', &bytes[i + 2..]).map_or(bytes.len(), |n| i + 2 + n)),
        b'/' if next == Some(b'*') => memchr::memmem::find(&bytes[i + 2..], b"*/").map(|n| i + 2 + n + 2),
        _ => None,
    }
}

pub(crate) fn strip_js_comments(text: &str) -> String {
    if !text.contains("//") && !text.contains("/*") {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let (bytes, mut copied, mut i) = (text.as_bytes(), 0usize, 0usize);
    while i < bytes.len() {
        let Some(end) = scan_js_token(text, i) else {
            i += 1;
            continue;
        };
        if bytes[i] == b'/' {
            out.push_str(&text[copied..i]);
            out.extend(std::iter::repeat_n(
                '\n',
                memchr::memchr_iter(b'\n', &bytes[i..end]).count(),
            ));
            copied = end;
        }
        i = end;
    }
    out.push_str(&text[copied..]);
    out
}

pub(crate) fn python_string_value(text: &str, node: Node<'_>) -> Option<String> {
    match node.kind() {
        "concatenated_string" => named_children(node)
            .into_iter()
            .map(|part| python_string_value(text, part))
            .collect(),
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
    if prefix.bytes().any(|b| matches!(b, b'b' | b'B' | b'f' | b'F')) {
        return None;
    }
    let quote = *rest.as_bytes().first()?;
    let d = if rest.len() >= 3 && rest.as_bytes()[..3] == [quote; 3] {
        3
    } else {
        1
    };
    if rest.len() < d * 2 || rest.as_bytes()[rest.len() - d..] != vec![quote; d] {
        return None;
    }
    let content = &rest[d..rest.len() - d];
    let is_raw = prefix.bytes().any(|byte| matches!(byte, b'r' | b'R'));
    Some(if is_raw {
        content.to_string()
    } else {
        unescape_python(content)
    })
}

fn unescape_python(content: &str) -> String {
    if !content.contains('\\') {
        return content.to_string();
    }
    let (mut output, mut cursor, bytes) = (String::with_capacity(content.len()), 0usize, content.as_bytes());
    while let Some(offset) = memchr::memchr(b'\\', &bytes[cursor..]) {
        output.push_str(&content[cursor..cursor + offset]);
        cursor += offset + 1;
        let Some(escaped) = content[cursor..].chars().next() else {
            output.push('\\');
            return output;
        };
        cursor += escaped.len_utf8();
        push_escape(content, &mut cursor, escaped, &mut output);
    }
    output.push_str(&content[cursor..]);
    output
}

fn push_escape(content: &str, cursor: &mut usize, escaped: char, output: &mut String) {
    if let Some(idx) = "abfnrtv".bytes().position(|b| char::from(b) == escaped) {
        return output.push(['\x07', '\x08', '\x0c', '\n', '\r', '\t', '\x0b'][idx]);
    }
    match escaped {
        '\n' => {}
        '\\' | '\'' | '"' => output.push(escaped),
        'x' => push_hex_escape(content, cursor, 2, b'x', output),
        'u' => push_hex_escape(content, cursor, 4, b'u', output),
        'U' => push_hex_escape(content, cursor, 8, b'U', output),
        '0'..='7' => push_octal_escape(content, cursor, escaped as u8, output),
        other => output.extend(['\\', other]),
    }
}

fn push_octal_escape(content: &str, cursor: &mut usize, escaped: u8, output: &mut String) {
    let rest = &content.as_bytes()[*cursor..];
    let n = rest.iter().take(2).take_while(|b| matches!(b, b'0'..=b'7')).count();
    let val = rest[..n]
        .iter()
        .fold(u32::from(escaped - b'0'), |a, &b| a * 8 + u32::from(b - b'0'));
    *cursor += n;
    output.push(char::from_u32(val).unwrap_or('\u{fffd}'));
}

fn push_hex_escape(content: &str, cursor: &mut usize, digits: usize, escaped: u8, output: &mut String) {
    let Some(s) = content
        .get(*cursor..*cursor + digits)
        .filter(|s| s.bytes().all(|b| b.is_ascii_hexdigit()))
    else {
        return output.extend(['\\', char::from(escaped)]);
    };
    *cursor += digits;
    output.push(char::from_u32(u32::from_str_radix(s, 16).unwrap_or(0)).unwrap_or('\u{fffd}'));
}
