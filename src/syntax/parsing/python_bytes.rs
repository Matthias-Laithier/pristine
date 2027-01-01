use std::borrow::Cow;
use std::sync::LazyLock;

use regex::Regex;

use super::python_scanner::{lazy_keyword_positions, unsupported_splat_positions};
use crate::syntax::Language;

const LAZY_KEYWORD_WIDTH: usize = 4;

static LAZY_IMPORT_PATTERN: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\blazy\s+(?:import|from)\b").ok());

pub(crate) fn normalized_python_splat_bytes(text: &str, content: &[u8]) -> Option<Vec<u8>> {
    let positions = unsupported_splat_positions(text);
    if positions.is_empty() {
        return None;
    }
    let mut output = content.to_vec();
    for position in positions {
        *output.get_mut(position)? = b' ';
    }
    Some(output)
}

pub fn parser_bytes<'a>(text: &'a str, language: Language, source_bytes: Option<&'a [u8]>) -> Cow<'a, [u8]> {
    let original = source_bytes.unwrap_or(text.as_bytes());
    if language != Language::Python || !text.contains("lazy") || !mentions_lazy_import(text) {
        return Cow::Borrowed(original);
    }
    let positions = lazy_keyword_positions(text);
    if positions.is_empty() {
        return Cow::Borrowed(original);
    }
    Cow::Owned(blank_lazy_keywords(text.as_bytes(), &positions))
}

fn mentions_lazy_import(text: &str) -> bool {
    LAZY_IMPORT_PATTERN
        .as_ref()
        .is_some_and(|pattern| pattern.is_match(text))
}

fn blank_lazy_keywords(bytes: &[u8], positions: &[usize]) -> Vec<u8> {
    let mut output = Vec::with_capacity(bytes.len());
    let mut cursor = 0;
    for &position in positions {
        output.extend_from_slice(bytes.get(cursor..position).unwrap_or_default());
        output.extend_from_slice(b"    ");
        cursor = position + LAZY_KEYWORD_WIDTH;
    }
    output.extend_from_slice(bytes.get(cursor..).unwrap_or_default());
    output
}
