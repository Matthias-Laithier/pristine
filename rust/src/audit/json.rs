use std::borrow::Cow;
use std::fmt;

use serde_json::{Map, Value};

use super::models::{DUPLICATE_FIELDS, NONFINITE_NUMBER, StrictValue};

pub const MAX_JSON_CHARACTERS: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MalformedNativeRecord(pub String);

impl fmt::Display for MalformedNativeRecord {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for MalformedNativeRecord {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodeError {
    Malformed(MalformedNativeRecord),
    InvalidJson,
}

impl DecodeError {
    pub fn message(&self) -> String {
        match self {
            Self::Malformed(error) => error.0.clone(),
            Self::InvalidJson => "invalid native JSON".to_string(),
        }
    }
}

pub(super) fn malformed(message: impl Into<String>) -> MalformedNativeRecord {
    MalformedNativeRecord(message.into())
}

fn decode_error(error: serde_json::Error) -> DecodeError {
    let message = error.to_string();
    match (message.contains(DUPLICATE_FIELDS), message.contains(NONFINITE_NUMBER)) {
        (true, _) => DecodeError::Malformed(malformed(DUPLICATE_FIELDS)),
        (false, true) => DecodeError::Malformed(malformed(NONFINITE_NUMBER)),
        _ => DecodeError::InvalidJson,
    }
}

pub fn decode_output(output: &str) -> Result<Map<String, Value>, DecodeError> {
    if output.chars().count() > MAX_JSON_CHARACTERS {
        return Err(DecodeError::Malformed(malformed("native JSON exceeds the size limit")));
    }
    if nonfinite_constant(output) {
        return Err(DecodeError::Malformed(malformed(NONFINITE_NUMBER)));
    }
    let sanitized = sanitize_surrogates(output);
    let parsed = serde_json::from_str::<StrictValue>(&sanitized).map_err(decode_error)?;
    match parsed.0 {
        Value::Object(document) => Ok(document),
        _ => Err(DecodeError::Malformed(malformed("native output is not an object"))),
    }
}

fn hex_quad(bytes: &[u8]) -> Option<u16> {
    let digits = bytes.get(..4)?;
    digits.iter().try_fold(0u16, |value, digit| {
        let digit = (*digit as char).to_digit(16)?;
        Some(value * 16 + digit as u16)
    })
}

fn paired_surrogate(bytes: &[u8], index: usize, first: Option<u16>) -> bool {
    first.is_some_and(|value| (0xd800..=0xdbff).contains(&value))
        && bytes.get(index + 6..index + 8) == Some(b"\\u")
        && bytes
            .get(index + 8..index + 12)
            .and_then(hex_quad)
            .is_some_and(|value| (0xdc00..=0xdfff).contains(&value))
}

fn escape(bytes: &[u8], index: usize) -> (usize, bool) {
    if bytes.get(index + 1) != Some(&b'u') || index + 6 > bytes.len() {
        return (2, false);
    }
    let first = hex_quad(&bytes[index + 2..index + 6]);
    if paired_surrogate(bytes, index, first) {
        return (12, false);
    }
    let replaced = first.is_some_and(|value| (0xd800..=0xdfff).contains(&value));
    (6, replaced)
}

fn push_escape(output: &mut Vec<u8>, bytes: &[u8], index: usize) -> (usize, bool) {
    let (width, replaced) = escape(bytes, index);
    if replaced {
        output.extend_from_slice(b"\\u0001");
        return (width, true);
    }
    let end = (index + width).min(bytes.len());
    output.extend_from_slice(&bytes[index..end]);
    (width, false)
}

fn sanitize_surrogates(input: &str) -> Cow<'_, str> {
    let bytes = input.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    let mut in_string = false;
    let mut changed = false;
    while index < bytes.len() {
        if in_string && bytes[index] == b'\\' {
            let (width, replaced) = push_escape(&mut output, bytes, index);
            changed |= replaced;
            index += width;
            continue;
        }
        output.push(bytes[index]);
        if bytes[index] == b'"' {
            in_string = !in_string;
        }
        index += 1;
    }
    if !changed {
        return Cow::Borrowed(input);
    }
    Cow::Owned(String::from_utf8(output).unwrap_or_else(|_| input.to_string()))
}

fn delimiter(byte: u8) -> bool {
    byte.is_ascii_whitespace() || matches!(byte, b':' | b',' | b'[' | b']' | b'}')
}

fn nonfinite_at(bytes: &[u8], index: usize) -> bool {
    [b"NaN".as_slice(), b"Infinity", b"-Infinity"]
        .into_iter()
        .any(|constant| {
            let end = index + constant.len();
            let prefix = index == 0 || delimiter(bytes[index - 1]);
            let suffix = end == bytes.len() || bytes.get(end).is_some_and(|byte| delimiter(*byte));
            prefix && suffix && bytes.get(index..end) == Some(constant)
        })
}

fn nonfinite_constant(input: &str) -> bool {
    let bytes = input.as_bytes();
    let mut in_string = false;
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'"' {
            in_string = !in_string;
            index += 1;
            continue;
        }
        if in_string && bytes[index] == b'\\' {
            index += 2;
            continue;
        }
        if !in_string && nonfinite_at(bytes, index) {
            return true;
        }
        index += 1;
    }
    false
}
