use std::borrow::Cow;

use memchr::memchr;

pub(crate) fn lowered(text: &str) -> Cow<'_, str> {
    if text.bytes().all(|byte| byte.is_ascii() && !byte.is_ascii_uppercase()) {
        return Cow::Borrowed(text);
    }
    Cow::Owned(text.to_lowercase())
}

fn marker_byte(first: u8, tail: &[u8]) -> Option<usize> {
    if !first.is_ascii_alphabetic() {
        return memchr(first, tail);
    }
    match (
        memchr(first.to_ascii_lowercase(), tail),
        memchr(first.to_ascii_uppercase(), tail),
    ) {
        (Some(lower), Some(upper)) => Some(lower.min(upper)),
        (Some(position), None) | (None, Some(position)) => Some(position),
        (None, None) => None,
    }
}

pub(crate) fn find_marker(haystack: &[u8], needle: &[u8], start: usize) -> Option<usize> {
    let (first, _) = needle.split_first()?;
    let mut offset = start;
    loop {
        let index = offset + marker_byte(*first, haystack.get(offset..)?)?;
        let window = haystack.get(index..index + needle.len())?;
        if window.eq_ignore_ascii_case(needle) {
            return Some(index);
        }
        offset = index + 1;
    }
}

pub(crate) fn marker_search(line: &str, marker: &str) -> bool {
    let bytes = line.as_bytes();
    let mut start = 0;
    while let Some(index) = find_marker(bytes, marker.as_bytes(), start) {
        if index == 0 || !matches!(bytes[index - 1], b'"' | b'\'' | b'`') {
            return true;
        }
        start = index + marker.len();
    }
    false
}
