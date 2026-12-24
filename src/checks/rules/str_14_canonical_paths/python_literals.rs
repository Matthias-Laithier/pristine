use tree_sitter::Node;

use crate::syntax::python_strings::is_constant_string;
use crate::syntax::{ParsedFile, named_children};

fn hex_escape(chars: &[char], index: &mut usize, escaped: char) -> Option<String> {
    let count = match escaped {
        'x' => 2,
        'u' => 4,
        _ => 8,
    };
    if *index + count > chars.len() {
        return None;
    }
    let digits: String = chars[*index..*index + count].iter().collect();
    let value = u32::from_str_radix(&digits, 16).ok()?;
    *index += count;
    Some(char::from_u32(value)?.to_string())
}

fn octal_escape(chars: &[char], index: &mut usize, escaped: char) -> Option<String> {
    let mut value = escaped.to_digit(8)?;
    let mut count = 1;
    while count < 3
        && let Some(next) = chars.get(*index)
        && let Some(digit) = next.to_digit(8)
    {
        value = value * 8 + digit;
        *index += 1;
        count += 1;
    }
    Some(char::from_u32(value)?.to_string())
}

fn decode_escape(chars: &[char], index: &mut usize) -> Option<String> {
    let escaped = *chars.get(*index)?;
    *index += 1;
    let simple = match escaped {
        '\n' => "",
        'n' => "\n",
        't' => "\t",
        'r' => "\r",
        'a' => "\x07",
        'b' => "\x08",
        'f' => "\x0c",
        'v' => "\x0b",
        '\\' => "\\",
        '\'' => "'",
        '"' => "\"",
        'x' | 'u' | 'U' => return hex_escape(chars, index, escaped),
        '0'..='7' => return octal_escape(chars, index, escaped),
        other => return Some(format!("\\{other}")),
    };
    Some(simple.to_string())
}

fn decode_escapes(content: &str) -> Option<String> {
    if !content.contains('\\') {
        return Some(content.to_string());
    }
    let chars: Vec<char> = content.chars().collect();
    let mut output = String::with_capacity(content.len());
    let mut index = 0;
    while index < chars.len() {
        if chars[index] != '\\' {
            output.push(chars[index]);
            index += 1;
            continue;
        }
        index += 1;
        if index == chars.len() {
            output.push('\\');
            break;
        }
        output.push_str(&decode_escape(&chars, &mut index)?);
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
