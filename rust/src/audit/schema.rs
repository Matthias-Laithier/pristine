use std::collections::HashSet;

use serde_json::{Map, Value};

use super::json::malformed;
pub use super::json::{DecodeError, MAX_JSON_CHARACTERS, MalformedNativeRecord, decode_output};

const RANGE_TYPES: [&str; 3] = ["SEMVER", "ECOSYSTEM", "GIT"];
const EVENT_FIELDS: [&str; 4] = ["introduced", "fixed", "last_affected", "limit"];
const ROOT_FIELDS: [&str; 2] = ["results", "experimental_config"];
const CONFIG_FIELDS: [&str; 1] = ["licenses"];
const LICENSE_FIELDS: [&str; 2] = ["summary", "allowlist"];
const SOURCE_RESULT_FIELDS: [&str; 2] = ["source", "packages"];
const SOURCE_FIELDS: [&str; 2] = ["path", "type"];
const PACKAGE_RESULT_FIELDS: [&str; 4] = ["package", "vulnerabilities", "groups", "dependency_groups"];
const PACKAGE_FIELDS: [&str; 4] = ["name", "version", "ecosystem", "purl"];
const GROUP_FIELDS: [&str; 3] = ["ids", "aliases", "max_severity"];
const ADVISORY_FIELDS: [&str; 15] = [
    "schema_version",
    "id",
    "modified",
    "published",
    "withdrawn",
    "aliases",
    "related",
    "upstream",
    "summary",
    "details",
    "affected",
    "references",
    "severity",
    "database_specific",
    "credits",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageIdentity {
    pub package: String,
    pub version: String,
    pub ecosystem: String,
}

pub(super) fn unique(values: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    values.into_iter().filter(|value| seen.insert(value.clone())).collect()
}

pub(super) fn allowed_fields(key: &str) -> &'static [&'static str] {
    match key {
        "root" => &ROOT_FIELDS,
        "config" => &CONFIG_FIELDS,
        "licenses" => &LICENSE_FIELDS,
        "source_result" => &SOURCE_RESULT_FIELDS,
        "source" => &SOURCE_FIELDS,
        "package_result" => &PACKAGE_RESULT_FIELDS,
        "package" => &PACKAGE_FIELDS,
        "group" => &GROUP_FIELDS,
        "advisory" => &ADVISORY_FIELDS,
        _ => &[],
    }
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
    (character == ' ' || (!character.is_control() && !character.is_whitespace()))
        && !matches!(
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
    value
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty() && !text.chars().all(char::is_whitespace) && text.chars().all(printable))
        .ok_or_else(|| malformed(format!("{context} is not nonempty printable text")))
}

pub fn texts(value: Option<&Value>, context: &str) -> Result<Vec<String>, MalformedNativeRecord> {
    array(value, context)?
        .iter()
        .map(|entry| text(Some(entry), context).map(str::to_string))
        .collect()
}

pub fn fields(document: &Map<String, Value>, allowed: &[&str], context: &str) -> Result<(), MalformedNativeRecord> {
    document
        .keys()
        .all(|key| allowed.contains(&key.as_str()))
        .then_some(())
        .ok_or_else(|| malformed(format!("{context} has unsupported fields")))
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

fn affected_releases(value: &Value, package: &PackageIdentity) -> Result<Vec<String>, MalformedNativeRecord> {
    let entry = object_record(Some(value), "affected entry")?;
    let identity = object_record(entry.get("package"), "affected package")?;
    let name = text(identity.get("name"), "affected package name")?;
    let ecosystem = text(identity.get("ecosystem"), "affected ecosystem")?;
    if name != package.package || ecosystem != package.ecosystem {
        return Ok(Vec::new());
    }
    entry.get("ranges").map_or_else(|| Ok(Vec::new()), range_releases)
}

pub fn fixed_versions(
    advisory: &Map<String, Value>,
    package: &PackageIdentity,
) -> Result<Vec<String>, MalformedNativeRecord> {
    let Some(affected) = advisory.get("affected") else {
        return Ok(Vec::new());
    };
    let releases = array(Some(affected), "advisory affected")?
        .iter()
        .map(|value| affected_releases(value, package))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(unique(releases.into_iter().flatten()))
}
