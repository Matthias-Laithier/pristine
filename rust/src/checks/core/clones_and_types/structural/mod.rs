use std::collections::BTreeMap;

use crate::reports::outcomes::CloneBlockRecord;

mod tokens;

pub use tokens::{Binding, Scopes, Slot, Tokens, hex_digest, sha256_hex, slot_for};

pub const MINIMUM_STATEMENTS: usize = 6;
pub const MINIMUM_FLAT_STATEMENTS: usize = 8;
pub const SEPARATOR: char = '\u{1f}';

const MAX_WITNESS_PAIRS: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructuralBody {
    pub path: String,
    pub line: usize,
    pub name: String,
    pub structural_hash: String,
    pub exact_hash: String,
    pub bindings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionBody {
    pub path: String,
    pub line: usize,
    pub name: String,
    pub shape: String,
}

pub fn encode_record(
    line: usize,
    structural_hash: &str,
    exact_hash: &str,
    name: &str,
    bindings: &[&str],
) -> CloneBlockRecord {
    let mut payload = String::with_capacity(structural_hash.len() + exact_hash.len() + name.len() + 16);
    for part in [structural_hash, exact_hash, name] {
        payload.push_str(part);
        payload.push(SEPARATOR);
    }
    payload.push_str(&bindings.join(","));
    (line, payload)
}

pub fn decode_record(path: &str, line: usize, payload: &str) -> Option<StructuralBody> {
    let mut parts = payload.split(SEPARATOR);
    let (Some(structural_hash), Some(exact_hash), Some(name), Some(bindings), None) =
        (parts.next(), parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    if structural_hash.is_empty() || exact_hash.is_empty() || name.is_empty() {
        return None;
    }
    let bindings = if bindings.is_empty() {
        Vec::new()
    } else {
        bindings.split(',').map(str::to_string).collect()
    };
    Some(StructuralBody {
        path: path.to_string(),
        line,
        name: name.to_string(),
        structural_hash: structural_hash.to_string(),
        exact_hash: exact_hash.to_string(),
        bindings,
    })
}

pub fn decode_records(path: &str, records: &[CloneBlockRecord]) -> Vec<StructuralBody> {
    records
        .iter()
        .filter_map(|(line, payload)| decode_record(path, *line, payload))
        .collect()
}

pub fn group_structural_clones(bodies: Vec<StructuralBody>) -> Vec<Vec<StructuralBody>> {
    let mut by_shape: BTreeMap<String, Vec<StructuralBody>> = BTreeMap::new();
    for body in bodies {
        by_shape.entry(body.structural_hash.clone()).or_default().push(body);
    }
    let mut groups: Vec<Vec<StructuralBody>> = by_shape.into_values().filter(|members| is_group(members)).collect();
    for group in &mut groups {
        group.sort_by(|left, right| body_key(left).cmp(&body_key(right)));
    }
    groups.sort_by(|left, right| left.first().map(body_key).cmp(&right.first().map(body_key)));
    groups
}

fn is_group(members: &[StructuralBody]) -> bool {
    if members.len() < 2 {
        return false;
    }
    let mut exact: Vec<&str> = members.iter().map(|member| member.exact_hash.as_str()).collect();
    exact.sort_unstable();
    exact.dedup();
    exact.len() > 1
}

fn body_key(body: &StructuralBody) -> (&str, usize, &str) {
    (body.path.as_str(), body.line, body.name.as_str())
}

pub fn distinct_counterparts<'a>(reported: &StructuralBody, group: &'a [StructuralBody]) -> Vec<&'a StructuralBody> {
    let mut seen: Vec<&str> = vec![reported.exact_hash.as_str()];
    let mut counterparts = Vec::new();
    for member in group {
        if seen.contains(&member.exact_hash.as_str()) {
            continue;
        }
        seen.push(member.exact_hash.as_str());
        counterparts.push(member);
    }
    counterparts
}

pub fn other_members(group: &[FunctionBody], reported: &FunctionBody) -> String {
    group
        .iter()
        .filter(|body| !std::ptr::eq(*body, reported))
        .map(|body| format!("{} at {}:{}", body.name, body.path, body.line))
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn is_reported<'a>(group: &'a [FunctionBody], checked: &rustc_hash::FxHashSet<&str>) -> Option<&'a FunctionBody> {
    group.iter().find(|body| checked.contains(body.path.as_str()))
}

pub fn format_witness(primary: &[String], other: &[String]) -> String {
    let pairs = renamed_pairs(primary, other);
    if pairs.is_empty() {
        return String::new();
    }
    let shown: Vec<String> = pairs
        .iter()
        .take(MAX_WITNESS_PAIRS)
        .map(|(left, right)| format!("{left}->{right}"))
        .collect();
    let suffix = if pairs.len() > MAX_WITNESS_PAIRS { ", ..." } else { "" };
    format!(" (renamed: {}{suffix})", shown.join(", "))
}

fn renamed_pairs(primary: &[String], other: &[String]) -> Vec<(String, String)> {
    if primary.len() != other.len() {
        return Vec::new();
    }
    let mut seen: Vec<(String, String)> = Vec::new();
    let mut pairs = Vec::new();
    for (left, right) in primary.iter().zip(other.iter()) {
        let pair = (left.clone(), right.clone());
        if left != right && !seen.contains(&pair) {
            seen.push(pair.clone());
            pairs.push(pair);
        }
    }
    pairs
}
