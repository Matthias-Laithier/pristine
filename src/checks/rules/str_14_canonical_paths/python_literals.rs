use tree_sitter::Node;

use crate::syntax::python_strings::is_constant_string;
use crate::syntax::{ParsedFile, named_children};

fn hex_escape(chars: &mut std::iter::Peekable<std::str::Chars<'_>>, escaped: char, output: &mut String) -> Option<()> {
    let count = match escaped {
        'x' => 2,
        'u' => 4,
        _ => 8,
    };
    let mut value = 0u32;
    for _ in 0..count {
        value = value * 16 + chars.next()?.to_digit(16)?;
    }
    output.push(char::from_u32(value)?);
    Some(())
}

fn octal_escape(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    escaped: char,
    output: &mut String,
) -> Option<()> {
    let mut value = escaped.to_digit(8)?;
    let mut count = 1;
    while count < 3
        && let Some(&next) = chars.peek()
        && let Some(digit) = next.to_digit(8)
    {
        chars.next();
        value = value * 8 + digit;
        count += 1;
    }
    output.push(char::from_u32(value)?);
    Some(())
}

fn decode_escape(chars: &mut std::iter::Peekable<std::str::Chars<'_>>, output: &mut String) -> Option<()> {
    let escaped = chars.next()?;
    let simple = match escaped {
        '\n' => return Some(()),
        'n' => '\n',
        't' => '\t',
        'r' => '\r',
        'a' => '\x07',
        'b' => '\x08',
        'f' => '\x0c',
        'v' => '\x0b',
        '\\' => '\\',
        '\'' => '\'',
        '"' => '"',
        'x' | 'u' | 'U' => return hex_escape(chars, escaped, output),
        '0'..='7' => return octal_escape(chars, escaped, output),
        other => {
            output.push('\\');
            other
        }
    };
    output.push(simple);
    Some(())
}

fn decode_escapes(content: &str) -> Option<String> {
    if !content.contains('\\') {
        return Some(content.to_string());
    }
    let mut chars = content.chars().peekable();
    let mut output = String::with_capacity(content.len());
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            output.push(ch);
            continue;
        }
        if chars.peek().is_none() {
            output.push('\\');
            break;
        }
        decode_escape(&mut chars, &mut output)?;
    }
    Some(output)
}

fn string_parts<'a>(parsed: &'a ParsedFile, node: Node<'_>) -> Option<(&'a str, bool)> {
    if node.kind() != "string" {
        return None;
    }
    let raw = parsed.node_text(node);
    let quote_index = raw.find(['\'', '"'])?;
    let prefix = &raw[..quote_index];
    if prefix.bytes().any(|byte| matches!(byte, b'b' | b'B' | b'f' | b'F')) {
        return None;
    }
    let quote = raw.as_bytes()[quote_index];
    let rest = &raw[quote_index..];
    let triple = rest.len() >= 3 && rest.as_bytes()[1] == quote && rest.as_bytes()[2] == quote;
    let delimiter = if triple { 3 } else { 1 };
    if rest.len() < delimiter * 2
        || !rest.as_bytes()[rest.len() - delimiter..]
            .iter()
            .all(|byte| *byte == quote)
    {
        return None;
    }
    let raw_prefix = prefix.bytes().any(|byte| matches!(byte, b'r' | b'R'));
    Some((&rest[delimiter..rest.len() - delimiter], raw_prefix))
}

pub(super) fn py_str(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    if !is_constant_string(node) {
        return None;
    }
    if node.kind() == "concatenated_string" {
        let mut value = String::new();
        for child in named_children(node) {
            value.push_str(&py_str(parsed, child)?);
        }
        return Some(value);
    }
    let (content, raw) = string_parts(parsed, node)?;
    raw.then(|| content.to_string()).or_else(|| decode_escapes(content))
}
