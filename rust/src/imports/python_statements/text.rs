use std::borrow::Cow;
use std::ops::Range;

use memchr::memmem;
use tree_sitter::Tree;

use crate::syntax::{Language, parse_tree};

fn is_identifier_byte(byte: u8) -> bool {
    byte == b'_' || byte.is_ascii_alphanumeric() || byte >= 0x80
}

fn lazy_range(bytes: &[u8], start: usize) -> Option<Range<usize>> {
    let mut probe = start;
    while probe < bytes.len() && matches!(bytes[probe], b' ' | b'\t' | b'\x0c') {
        probe += 1;
    }
    let end = probe.checked_add(4)?;
    if bytes.get(probe..end)? != b"lazy" {
        return None;
    }
    if probe > 0 && is_identifier_byte(bytes[probe - 1]) {
        return None;
    }
    let mut after = end;
    while after < bytes.len() && matches!(bytes[after], b' ' | b'\t') {
        after += 1;
    }
    let rest = &bytes[after..];
    let length = if rest.starts_with(b"import") {
        6
    } else if rest.starts_with(b"from") {
        4
    } else {
        return None;
    };
    let boundary = after + length;
    if boundary < bytes.len() && is_identifier_byte(bytes[boundary]) {
        return None;
    }
    Some(probe..end)
}

fn blank_at(bytes: &[u8], statement_start: usize, replacement: &mut Option<Vec<u8>>) {
    if let Some(range) = lazy_range(bytes, statement_start) {
        let buffer = replacement.get_or_insert_with(|| bytes.to_vec());
        buffer[range].copy_from_slice(b"    ");
    }
}

fn blank_lazy_keywords(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut replacement = None;
    let mut statement_start = 0usize;
    for (index, byte) in bytes.iter().copied().enumerate() {
        if byte == b'\n' {
            statement_start = index + 1;
            continue;
        }
        if index == statement_start {
            blank_at(bytes, statement_start, &mut replacement);
        }
        if byte == b';' {
            statement_start = index + 1;
        }
    }
    replacement
}

fn blank_lazy_keyword(text: &str) -> Cow<'_, str> {
    if !text.contains("lazy") {
        return Cow::Borrowed(text);
    }
    match blank_lazy_keywords(text.as_bytes()) {
        Some(buffer) => Cow::Owned(
            String::from_utf8(buffer).unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned()),
        ),
        None => Cow::Borrowed(text),
    }
}

pub fn parse_python_ast(text: &str) -> Option<Tree> {
    let bytes = blank_lazy_keyword(text);
    let tree = parse_tree(Language::Python, bytes.as_bytes())?;
    (!tree.root_node().has_error()).then_some(tree)
}

pub fn fold_identifiers(text: &str) -> Cow<'_, str> {
    if text.is_ascii() || !has_compatibility_spelling(text.as_bytes()) {
        return Cow::Borrowed(text);
    }
    let mut folded: Option<String> = None;
    let mut last = 0;
    for (index, ch) in text.char_indices() {
        let Some(replacement) = fold_compatibility(ch) else {
            continue;
        };
        let buffer = folded.get_or_insert_with(|| String::with_capacity(text.len()));
        buffer.push_str(&text[last..index]);
        buffer.push(replacement);
        last = index + ch.len_utf8();
    }
    folded.map_or(Cow::Borrowed(text), |mut buffer| {
        buffer.push_str(&text[last..]);
        Cow::Owned(buffer)
    })
}

fn has_compatibility_spelling(bytes: &[u8]) -> bool {
    memmem::find(bytes, &[0xEF, 0xBC]).is_some()
        || memmem::find(bytes, &[0xEF, 0xBD]).is_some()
        || memmem::find(bytes, b"\xE3\x80\x80").is_some()
}

fn fold_compatibility(ch: char) -> Option<char> {
    match ch {
        '\u{FF01}'..='\u{FF5E}' => char::from_u32(ch as u32 - 0xFEE0),
        '\u{3000}' => Some(' '),
        _ => None,
    }
}

fn push_escaped(out: &mut String, escaped: char) {
    match escaped {
        'n' => out.push('\n'),
        't' => out.push('\t'),
        'r' => out.push('\r'),
        '\\' | '\'' | '"' => out.push(escaped),
        '\n' => {}
        other => out.extend(['\\', other]),
    }
}

pub(super) fn unescape_python_string(content: &str) -> String {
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
        push_escaped(&mut out, escaped);
    }
    out
}
