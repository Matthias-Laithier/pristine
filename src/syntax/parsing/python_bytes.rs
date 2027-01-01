use std::borrow::Cow;
use std::sync::LazyLock;

use regex::Regex;

use super::python_scanner::{lazy_keyword_positions, unsupported_splat_positions};
use crate::syntax::Language;

const LAZY_KEYWORD_WIDTH: usize = "lazy".len();
const SPLAT_WIDTH: usize = "*".len();

static LAZY_IMPORT_PATTERN: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\blazy\s+(?:import|from)\b").ok());

pub(crate) fn normalized_python_splat_bytes(text: &str, content: &[u8]) -> Option<Vec<u8>> {
    let positions = unsupported_splat_positions(text);
    (!positions.is_empty()).then(|| blank_tokens(content, &positions, SPLAT_WIDTH))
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
    Cow::Owned(blank_tokens(text.as_bytes(), &positions, LAZY_KEYWORD_WIDTH))
}

fn mentions_lazy_import(text: &str) -> bool {
    LAZY_IMPORT_PATTERN
        .as_ref()
        .is_some_and(|pattern| pattern.is_match(text))
}

fn blank_tokens(content: &[u8], positions: &[usize], width: usize) -> Vec<u8> {
    let mut output = content.to_vec();
    for &position in positions {
        output[position..position + width].fill(b' ');
    }
    output
}
