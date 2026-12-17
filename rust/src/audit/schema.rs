use std::borrow::Cow;
use std::fmt;

use serde::de::{MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Number, Value};

pub const MAX_JSON_CHARACTERS: usize = 8 * 1024 * 1024;
const RANGE_TYPES: [&str; 3] = ["SEMVER", "ECOSYSTEM", "GIT"];
const EVENT_FIELDS: [&str; 4] = ["introduced", "fixed", "last_affected", "limit"];
const DUPLICATE_FIELDS: &str = "native JSON has duplicate fields";
const NONFINITE_NUMBER: &str = "native JSON has a nonfinite number";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageIdentity {
    pub package: String,
    pub version: String,
    pub ecosystem: String,
}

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

fn malformed(message: impl Into<String>) -> MalformedNativeRecord {
    MalformedNativeRecord(message.into())
}

struct StrictValue(Value);

struct StrictVisitor;

impl<'de> Visitor<'de> for StrictVisitor {
    type Value = StrictValue;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON value")
    }

    fn visit_bool<E>(self, value: bool) -> Result<Self::Value, E> {
        Ok(StrictValue(Value::Bool(value)))
    }

    fn visit_i64<E>(self, value: i64) -> Result<Self::Value, E> {
        Ok(StrictValue(Value::Number(value.into())))
    }

    fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E> {
        Ok(StrictValue(Value::Number(value.into())))
    }

    fn visit_f64<E>(self, value: f64) -> Result<Self::Value, E>
    where
        E: serde::de::Error,
    {
        Number::from_f64(value)
            .map(|number| StrictValue(Value::Number(number)))
            .ok_or_else(|| E::custom(NONFINITE_NUMBER))
    }

    fn visit_str<E>(self, value: &str) -> Result<Self::Value, E> {
        Ok(StrictValue(Value::String(value.to_string())))
    }

    fn visit_string<E>(self, value: String) -> Result<Self::Value, E> {
        Ok(StrictValue(Value::String(value)))
    }

    fn visit_none<E>(self) -> Result<Self::Value, E> {
        Ok(StrictValue(Value::Null))
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(StrictValue(Value::Null))
    }

    fn visit_seq<A>(self, mut sequence: A) -> Result<Self::Value, A::Error>
    where
        A: SeqAccess<'de>,
    {
        let mut values = Vec::new();
        while let Some(value) = sequence.next_element::<StrictValue>()? {
            values.push(value.0);
        }
        Ok(StrictValue(Value::Array(values)))
    }

    fn visit_map<A>(self, mut input: A) -> Result<Self::Value, A::Error>
    where
        A: MapAccess<'de>,
    {
        let mut document = Map::new();
        while let Some((key, value)) = input.next_entry::<String, StrictValue>()? {
            if document.contains_key(&key) {
                return Err(serde::de::Error::custom(DUPLICATE_FIELDS));
            }
            document.insert(key, value.0);
        }
        Ok(StrictValue(Value::Object(document)))
    }
}

impl<'de> Deserialize<'de> for StrictValue {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_any(StrictVisitor)
    }
}

fn hex_quad(bytes: &[u8]) -> Option<u16> {
    let digits = bytes.get(..4)?;
    digits.iter().try_fold(0u16, |value, digit| {
        let digit = (*digit as char).to_digit(16)?;
        Some(value * 16 + digit as u16)
    })
}

fn sanitize_surrogates(input: &str) -> Cow<'_, str> {
    let bytes = input.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    let mut in_string = false;
    let mut changed = false;
    while index < bytes.len() {
        if !in_string {
            output.push(bytes[index]);
            in_string = bytes[index] == b'"';
            index += 1;
            continue;
        }
        if bytes[index] == b'"' {
            output.push(bytes[index]);
            in_string = false;
            index += 1;
            continue;
        }
        if bytes[index] != b'\\' {
            output.push(bytes[index]);
            index += 1;
            continue;
        }
        if bytes.get(index + 1) != Some(&b'u') || index + 6 > bytes.len() {
            output.extend_from_slice(&bytes[index..(index + 2).min(bytes.len())]);
            index += 2;
            continue;
        }
        let first = hex_quad(&bytes[index + 2..index + 6]);
        let paired = first.is_some_and(|value| (0xd800..=0xdbff).contains(&value))
            && bytes.get(index + 6..index + 8) == Some(b"\\u")
            && bytes
                .get(index + 8..index + 12)
                .and_then(hex_quad)
                .is_some_and(|value| (0xdc00..=0xdfff).contains(&value));
        if paired {
            output.extend_from_slice(&bytes[index..index + 12]);
            index += 12;
        } else if first.is_some_and(|value| (0xd800..=0xdfff).contains(&value)) {
            output.extend_from_slice(b"\\u0001");
            index += 6;
            changed = true;
        } else {
            output.extend_from_slice(&bytes[index..index + 6]);
            index += 6;
        }
    }
    if changed {
        Cow::Owned(String::from_utf8(output).unwrap_or_else(|_| input.to_string()))
    } else {
        Cow::Borrowed(input)
    }
}

fn delimiter(byte: u8) -> bool {
    byte.is_ascii_whitespace() || matches!(byte, b':' | b',' | b'[' | b']' | b'}')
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
        if !in_string {
            for constant in [b"NaN".as_slice(), b"Infinity", b"-Infinity"] {
                let end = index + constant.len();
                let prefix = index == 0 || delimiter(bytes[index - 1]);
                let suffix = end == bytes.len() || bytes.get(end).is_some_and(|b| delimiter(*b));
                if prefix && suffix && bytes.get(index..end) == Some(constant) {
                    return true;
                }
            }
        }
        index += 1;
    }
    false
}

pub fn decode_output(output: &str) -> Result<Map<String, Value>, DecodeError> {
    if output.chars().count() > MAX_JSON_CHARACTERS {
        return Err(DecodeError::Malformed(malformed("native JSON exceeds the size limit")));
    }
    if nonfinite_constant(output) {
        return Err(DecodeError::Malformed(malformed(NONFINITE_NUMBER)));
    }
    let sanitized = sanitize_surrogates(output);
    let parsed = serde_json::from_str::<StrictValue>(&sanitized).map_err(|error| {
        let message = error.to_string();
        if message.contains(DUPLICATE_FIELDS) {
            DecodeError::Malformed(malformed(DUPLICATE_FIELDS))
        } else if message.contains(NONFINITE_NUMBER) {
            DecodeError::Malformed(malformed(NONFINITE_NUMBER))
        } else {
            DecodeError::InvalidJson
        }
    })?;
    object_record(Some(&parsed.0), "native output")
        .cloned()
        .map_err(DecodeError::Malformed)
}

pub fn object_record<'a>(
    value: Option<&'a Value>,
    context: &str,
) -> Result<&'a Map<String, Value>, MalformedNativeRecord> {
    value
        .and_then(Value::as_object)
        .ok_or_else(|| malformed(format!("{context} is not an object")))
}

pub fn array<'a>(value: Option<&'a Value>, context: &str) -> Result<&'a Vec<Value>, MalformedNativeRecord> {
    value
        .and_then(Value::as_array)
        .ok_or_else(|| malformed(format!("{context} is not an array")))
}

fn printable(character: char) -> bool {
    if character == ' ' {
        return true;
    }
    if character.is_control() || character.is_whitespace() {
        return false;
    }
    !matches!(
        character,
        '\u{00ad}'
            | '\u{061c}'
            | '\u{180e}'
            | '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206f}'
            | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}'
            | '\u{fffe}' | '\u{ffff}'
    )
}

pub fn text<'a>(value: Option<&'a Value>, context: &str) -> Result<&'a str, MalformedNativeRecord> {
    let valid = value
        .and_then(Value::as_str)
        .is_some_and(|text| !text.is_empty() && !text.chars().all(char::is_whitespace) && text.chars().all(printable));
    if valid {
        Ok(value.and_then(Value::as_str).unwrap_or_default())
    } else {
        Err(malformed(format!("{context} is not nonempty printable text")))
    }
}

pub fn texts(value: Option<&Value>, context: &str) -> Result<Vec<String>, MalformedNativeRecord> {
    array(value, context)?
        .iter()
        .map(|entry| text(Some(entry), context).map(str::to_string))
        .collect()
}

pub fn fields(document: &Map<String, Value>, allowed: &[&str], context: &str) -> Result<(), MalformedNativeRecord> {
    if document.keys().all(|key| allowed.contains(&key.as_str())) {
        Ok(())
    } else {
        Err(malformed(format!("{context} has unsupported fields")))
    }
}

fn event_releases(interval: &Map<String, Value>, allow_fixed: bool) -> Result<Vec<String>, MalformedNativeRecord> {
    let mut releases = Vec::new();
    for value in array(interval.get("events"), "range events")? {
        let event = object_record(Some(value), "range event")?;
        fields(event, &EVENT_FIELDS, "range event")?;
        if event.len() != 1 {
            return Err(malformed("range event must have exactly one boundary"));
        }
        let boundary = text(event.values().next(), "range boundary")?;
        if allow_fixed && event.contains_key("fixed") {
            releases.push(boundary.to_string());
        }
    }
    Ok(releases)
}

fn range_releases(value: &Value) -> Result<Vec<String>, MalformedNativeRecord> {
    let mut releases = Vec::new();
    for value in array(Some(value), "affected ranges")? {
        let interval = object_record(Some(value), "affected range")?;
        let range_type = text(interval.get("type"), "range type")?;
        if !RANGE_TYPES.contains(&range_type) {
            return Err(malformed("unsupported affected range type"));
        }
        releases.extend(event_releases(interval, range_type != "GIT")?);
    }
    Ok(releases)
}

pub fn fixed_versions(
    advisory: &Map<String, Value>,
    package: &PackageIdentity,
) -> Result<Vec<String>, MalformedNativeRecord> {
    let Some(affected) = advisory.get("affected") else {
        return Ok(Vec::new());
    };
    let mut releases = Vec::new();
    for value in array(Some(affected), "advisory affected")? {
        let entry = object_record(Some(value), "affected entry")?;
        let identity = object_record(entry.get("package"), "affected package")?;
        let name = text(identity.get("name"), "affected package name")?;
        let ecosystem = text(identity.get("ecosystem"), "affected ecosystem")?;
        if name == package.package && ecosystem == package.ecosystem {
            if let Some(ranges) = entry.get("ranges") {
                releases.extend(range_releases(ranges)?);
            }
        }
    }
    let mut unique = Vec::new();
    for release in releases {
        if !unique.contains(&release) {
            unique.push(release);
        }
    }
    Ok(unique)
}
