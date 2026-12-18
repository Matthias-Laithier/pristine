use std::borrow::Cow;
use std::sync::LazyLock;

use regex::{Captures, Regex};

use super::bytes::skip_horizontal_space;
use crate::syntax::Language;

const TYPEOF_STUB: &str = "typeof _";

static EXPORT_TYPE_STAR: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?m)^([ \t]*export[ \t]+)type([ \t]+\*)").ok());
static TYPEOF_IMPORT: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r#"\btypeof[ \t]+import[ \t]*\([ \t]*(?:"(?:\\.|[^\\'"\n])*"|'(?:\\.|[^\\'"\n])*')[ \t]*\)"#).ok()
});

pub fn normalized_script_bytes(text: &str, language: Language) -> Option<Vec<u8>> {
    if !matches!(language, Language::TypeScript | Language::Tsx) {
        return None;
    }
    let mut output = Cow::Borrowed(text);
    if text.contains("export") && text.contains('*') {
        output = Cow::Owned(replace_export_type_star(output.as_ref()));
    }
    if output.contains("typeof") && output.contains("import") {
        output = Cow::Owned(replace_typeof_import(output.as_ref()));
    }
    if language == Language::Tsx && output.contains('&') {
        output = Cow::Owned(normalize_jsx_amps(output.as_ref()));
    }
    (output.as_ref() != text).then(|| output.into_owned().into_bytes())
}

fn replace_export_type_star(text: &str) -> String {
    let Some(pattern) = EXPORT_TYPE_STAR.as_ref() else {
        return text.to_string();
    };
    pattern
        .replace_all(text, |captures: &Captures<'_>| {
            format!("{}    {}", &captures[1], &captures[2])
        })
        .into_owned()
}

fn replace_typeof_import(text: &str) -> String {
    let Some(pattern) = TYPEOF_IMPORT.as_ref() else {
        return text.to_string();
    };
    pattern
        .replace_all(text, |captures: &Captures<'_>| {
            let mut replacement = String::with_capacity(captures[0].len());
            replacement.push_str(TYPEOF_STUB);
            replacement.extend(std::iter::repeat_n(' ', captures[0].len() - TYPEOF_STUB.len()));
            replacement
        })
        .into_owned()
}

fn normalize_jsx_amps(text: &str) -> String {
    let mut output = text.as_bytes().to_vec();
    for quote in *b"\"'" {
        while let Some(position) = find_jsx_amp(&output, quote) {
            output[position] = b'_';
        }
    }
    String::from_utf8_lossy(&output).into_owned()
}

fn find_jsx_amp(bytes: &[u8], quote: u8) -> Option<usize> {
    (0..bytes.len())
        .filter(|equal| bytes[*equal] == b'=')
        .find_map(|equal| attribute_amp(bytes, equal, quote))
}

fn attribute_amp(bytes: &[u8], equal: usize, quote: u8) -> Option<usize> {
    let start = skip_horizontal_space(bytes, equal + 1);
    if bytes.get(start) != Some(&quote) {
        return None;
    }
    let mut cursor = start + 1;
    while let Some(&byte) = bytes.get(cursor) {
        if byte == quote || byte == b'\n' {
            return None;
        }
        match amp_step(bytes, cursor, quote) {
            AmpStep::Skip => cursor += 1,
            AmpStep::Resume(end) => cursor = end,
            AmpStep::Found => return Some(cursor),
            AmpStep::Broken => return None,
        }
    }
    None
}

enum AmpStep {
    Skip,
    Resume(usize),
    Found,
    Broken,
}

fn amp_step(bytes: &[u8], cursor: usize, quote: u8) -> AmpStep {
    if bytes[cursor] != b'&' || !bytes.get(cursor + 1).is_some_and(u8::is_ascii_alphabetic) {
        return AmpStep::Skip;
    }
    let mut end = cursor + 2;
    while bytes.get(end).is_some_and(u8::is_ascii_alphanumeric) {
        end += 1;
    }
    let mut lookahead = end;
    while let Some(&byte) = bytes.get(lookahead) {
        if byte == quote || byte == b'&' {
            return AmpStep::Found;
        }
        if byte == b';' {
            return AmpStep::Resume(end);
        }
        if byte == b'\n' {
            return AmpStep::Broken;
        }
        lookahead += 1;
    }
    AmpStep::Broken
}
