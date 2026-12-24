use std::collections::BTreeSet;
use std::sync::LazyLock;

use regex::{Captures, Regex};

use super::script_fields::{body_fields, skip_ws};
use super::{ExtractedType, MIN_FIELDS};

static NOISE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r#""(?:\\.|[^"\\\n])*"|'(?:\\.|[^'\\\n])*'|`(?:\\.|[^`\\])*`|(//[^\n]*|/\*[\s\S]*?\*/)"#).ok()
});
static DECLARATION: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?:^|\n)(?:export[ \t]+)?(declare[ \t]+)?(interface|type)[ \t]+([A-Za-z_$][\w$]*)").ok()
});
static RAW_DECLARATION_CANDIDATE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?:^|\n|\*/|`)(?:export[^\n]*|declare[^\n]*)?(?:interface|type)[ \t]+[A-Za-z_$]").ok()
});
static EXTENDS: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\Aextends\b").ok());

fn strip_noise(text: &str) -> String {
    let Some(noise) = NOISE.as_ref() else {
        return text.to_string();
    };
    noise
        .replace_all(text, |captures: &Captures<'_>| {
            let matched = captures.get(0).map_or("", |found| found.as_str());
            let newlines = memchr::memchr_iter(b'\n', matched.as_bytes()).count();
            if newlines == 0 {
                " ".to_string()
            } else {
                "\n".repeat(newlines)
            }
        })
        .into_owned()
}

fn skip_balanced(text: &str, position: usize, open: char, close: char) -> isize {
    let bytes = text.as_bytes();
    if position >= bytes.len() || bytes[position] != open as u8 {
        return position as isize;
    }
    let mut depth = 0i32;
    let mut index = position;
    while index < bytes.len() {
        if open == '<' && bytes[index..].starts_with(b"=>") {
            index += 2;
            continue;
        }
        let byte = bytes[index];
        depth += i32::from(byte == open as u8) - i32::from(byte == close as u8);
        if depth == 0 {
            return (index + 1) as isize;
        }
        index += 1;
    }
    -1
}

fn strip_angles(raw: &str) -> String {
    let mut cleaned = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut position = 0usize;
    while position < bytes.len() {
        if bytes[position] != b'<' {
            let Some(character) = raw[position..].chars().next() else {
                break;
            };
            cleaned.push(character);
            position += character.len_utf8();
            continue;
        }
        let next = skip_balanced(raw, position, '<', '>');
        if next < 0 {
            break;
        }
        position = next as usize;
    }
    cleaned
}

fn is_identifier(token: &str) -> bool {
    let mut characters = token.chars();
    let first = characters
        .next()
        .is_some_and(|character| character.is_alphabetic() || matches!(character, '_' | '$'));
    first && characters.all(|character| character.is_alphanumeric() || matches!(character, '_' | '$'))
}

fn parse_extends(raw: &str) -> BTreeSet<String> {
    strip_angles(raw)
        .split(',')
        .filter_map(|part| {
            let token = part.trim().rsplit('.').next().unwrap_or("");
            is_identifier(token).then(|| token.to_string())
        })
        .collect()
}

fn scan_to_brace(text: &str, position: usize) -> isize {
    let bytes = text.as_bytes();
    let mut index = position;
    while index < bytes.len() && !matches!(bytes[index], b'{' | b';' | b'=') {
        let next = if bytes[index] == b'<' {
            skip_balanced(text, index, '<', '>')
        } else {
            (index + 1) as isize
        };
        if next < 0 {
            return -1;
        }
        index = next as usize;
    }
    index as isize
}

fn header_body(text: &str, position: usize) -> Option<usize> {
    let position = skip_balanced(text, skip_ws(text, position), '<', '>');
    (position >= 0).then(|| skip_ws(text, position as usize))
}

fn interface_header(text: &str, position: usize) -> Option<(usize, BTreeSet<String>)> {
    let mut position = header_body(text, position)?;
    let mut bases = BTreeSet::new();
    if let Some(extends) = EXTENDS
        .as_ref()
        .and_then(|regex| regex.find(&text[position..]))
        .filter(|extends| extends.start() == 0)
    {
        let end = scan_to_brace(text, position + extends.end());
        if end < 0 {
            return None;
        }
        bases = parse_extends(&text[position + extends.end()..end as usize]);
        position = end as usize;
    }
    (text.as_bytes().get(position) == Some(&b'{')).then_some((position, bases))
}

fn type_alias_header(text: &str, position: usize) -> Option<(usize, BTreeSet<String>)> {
    let position = header_body(text, position)?;
    if text.as_bytes().get(position) != Some(&b'=') {
        return None;
    }
    let position = skip_ws(text, position + 1);
    (text.as_bytes().get(position) == Some(&b'{')).then_some((position, BTreeSet::new()))
}

fn declaration_record(cleaned: &str, captures: &Captures<'_>) -> Option<ExtractedType> {
    if captures.get(1).is_some() {
        return None;
    }
    let kind = captures.get(2)?;
    let name = captures.get(3)?;
    let end = captures.get(0).map_or(kind.end(), |found| found.end());
    let (brace_start, bases) = if kind.as_str() == "interface" {
        interface_header(cleaned, end)?
    } else {
        type_alias_header(cleaned, end)?
    };
    let brace_end = skip_balanced(cleaned, brace_start, '{', '}');
    if brace_end < 0 {
        return None;
    }
    let fields = body_fields(&cleaned[brace_start + 1..(brace_end as usize) - 1]);
    (fields.len() >= MIN_FIELDS).then(|| ExtractedType {
        name: name.as_str().to_string(),
        line: memchr::memchr_iter(b'\n', &cleaned.as_bytes()[..kind.start()]).count() + 1,
        fields,
        bases,
    })
}

pub fn extract_script_types(text: &str) -> Vec<ExtractedType> {
    if !text.contains("interface ") && !text.contains("type ") {
        return Vec::new();
    }
    if !RAW_DECLARATION_CANDIDATE
        .as_ref()
        .is_some_and(|regex| regex.is_match(text))
    {
        return Vec::new();
    }
    let cleaned = strip_noise(text);
    let Some(declaration) = DECLARATION.as_ref() else {
        return Vec::new();
    };
    declaration
        .captures_iter(&cleaned)
        .filter_map(|captures| declaration_record(&cleaned, &captures))
        .collect()
}
