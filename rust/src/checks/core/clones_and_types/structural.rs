//! Shared structural-clone records and grouping for STR-22.

use std::collections::BTreeMap;

use sha2::{Digest, Sha256};

use crate::reports::outcomes::CloneBlockRecord;

pub const MINIMUM_STATEMENTS: usize = 6;
pub const MINIMUM_FLAT_STATEMENTS: usize = 8;
pub const MAX_WITNESS_PAIRS: usize = 4;
const RECORD_PARTS: usize = 4;
pub const SEPARATOR: char = '\u{1f}';

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructuralBody {
    pub path: String,
    pub line: usize,
    pub name: String,
    pub structural_hash: String,
    pub exact_hash: String,
    pub bindings: Vec<String>,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push(HEX[usize::from(byte >> 4)] as char);
        out.push(HEX[usize::from(byte & 0x0f)] as char);
    }
    out
}

pub fn hash_parts(parts: &[String]) -> String {
    sha256_hex(parts.join("\0").as_bytes())
}

pub fn encode_record(
    line: usize,
    structural_hash: &str,
    exact_hash: &str,
    name: &str,
    bindings: &[String],
) -> CloneBlockRecord {
    (
        line,
        format!(
            "{structural_hash}{SEPARATOR}{exact_hash}{SEPARATOR}{name}{SEPARATOR}{}",
            bindings.join(",")
        ),
    )
}

pub fn decode_record(path: &str, line: usize, payload: &str) -> Option<StructuralBody> {
    let parts: Vec<&str> = payload.split(SEPARATOR).collect();
    if parts.len() != RECORD_PARTS {
        return None;
    }
    let structural_hash = parts[0];
    let exact_hash = parts[1];
    let name = parts[2];
    if structural_hash.is_empty() || exact_hash.is_empty() || name.is_empty() {
        return None;
    }
    let bindings = if parts[3].is_empty() {
        Vec::new()
    } else {
        parts[3].split(',').map(str::to_string).collect()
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

pub fn renamed_pairs(primary: &[String], other: &[String]) -> Vec<(String, String)> {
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

pub fn format_witness(primary: &[String], other: &[String]) -> String {
    let pairs = renamed_pairs(primary, other);
    if pairs.is_empty() {
        return String::new();
    }
    let shown = pairs
        .iter()
        .take(MAX_WITNESS_PAIRS)
        .map(|(left, right)| format!("{left}->{right}"))
        .collect::<Vec<_>>()
        .join(", ");
    let suffix = if pairs.len() > MAX_WITNESS_PAIRS { ", ..." } else { "" };
    format!(" (renamed: {shown}{suffix})")
}

pub fn distinct_counterparts<'a>(reported: &StructuralBody, group: &'a [StructuralBody]) -> Vec<&'a StructuralBody> {
    let mut seen_exact: Vec<&str> = vec![reported.exact_hash.as_str()];
    let mut counterparts = Vec::new();
    for member in group {
        if seen_exact.contains(&member.exact_hash.as_str()) {
            continue;
        }
        seen_exact.push(member.exact_hash.as_str());
        counterparts.push(member);
    }
    counterparts
}

pub fn group_structural_clones(bodies: Vec<StructuralBody>) -> Vec<Vec<StructuralBody>> {
    let mut by_shape: BTreeMap<String, Vec<StructuralBody>> = BTreeMap::new();
    for body in bodies {
        by_shape.entry(body.structural_hash.clone()).or_default().push(body);
    }
    let mut groups: Vec<Vec<StructuralBody>> = by_shape
        .into_values()
        .filter(|members| {
            members.len() > 1
                && members
                    .iter()
                    .map(|member| member.exact_hash.as_str())
                    .collect::<std::collections::BTreeSet<_>>()
                    .len()
                    > 1
        })
        .map(|mut members| {
            members.sort_by(|left, right| {
                (left.path.as_str(), left.line, left.name.as_str()).cmp(&(
                    right.path.as_str(),
                    right.line,
                    right.name.as_str(),
                ))
            });
            members
        })
        .collect();
    groups.sort_by(|left, right| {
        let first = left.first().expect("non-empty group");
        let other = right.first().expect("non-empty group");
        (first.path.as_str(), first.line, first.name.as_str()).cmp(&(
            other.path.as_str(),
            other.line,
            other.name.as_str(),
        ))
    });
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(path: &str, line: usize, name: &str, structural: &str, exact: &str, bindings: &[&str]) -> StructuralBody {
        StructuralBody {
            path: path.to_string(),
            line,
            name: name.to_string(),
            structural_hash: structural.to_string(),
            exact_hash: exact.to_string(),
            bindings: bindings.iter().map(|value| (*value).to_string()).collect(),
        }
    }

    #[test]
    fn records_round_trip_through_the_payload_format() {
        let record = encode_record(7, "abc", "def", "settle", &["total".to_string(), "line".to_string()]);
        assert_eq!(record.0, 7);
        let decoded = decode_record("a.py", record.0, &record.1).expect("decoded");
        assert_eq!(decoded.structural_hash, "abc");
        assert_eq!(decoded.exact_hash, "def");
        assert_eq!(decoded.name, "settle");
        assert_eq!(decoded.bindings, vec!["total".to_string(), "line".to_string()]);
        assert!(decode_record("a.py", 1, "incomplete").is_none());
        assert!(decode_record("a.py", 1, "\u{1f}\u{1f}\u{1f}").is_none());
    }

    #[test]
    fn groups_require_distinct_exact_hashes() {
        let bodies = vec![
            body("a.py", 1, "f", "same", "one", &[]),
            body("b.py", 1, "g", "same", "two", &[]),
            body("c.py", 1, "h", "other", "three", &[]),
            body("d.py", 1, "i", "other", "three", &[]),
        ];
        let groups = group_structural_clones(bodies);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].len(), 2);
        assert_eq!(groups[0][0].path, "a.py");
    }

    #[test]
    fn witnesses_list_renames_up_to_four_pairs() {
        let pairs = renamed_pairs(
            &[
                "a".to_string(),
                "b".to_string(),
                "c".to_string(),
                "d".to_string(),
                "e".to_string(),
            ],
            &[
                "v".to_string(),
                "w".to_string(),
                "x".to_string(),
                "y".to_string(),
                "z".to_string(),
            ],
        );
        assert_eq!(pairs.len(), 5);
        assert_eq!(
            format_witness(&["a".to_string(), "b".to_string()], &["v".to_string(), "w".to_string()]),
            " (renamed: a->v, b->w)"
        );
        let long = format_witness(
            &[
                "a".to_string(),
                "b".to_string(),
                "c".to_string(),
                "d".to_string(),
                "e".to_string(),
            ],
            &[
                "v".to_string(),
                "w".to_string(),
                "x".to_string(),
                "y".to_string(),
                "z".to_string(),
            ],
        );
        assert!(long.ends_with(", ...)"), "{long}");
    }

    #[test]
    fn counterparts_skip_identical_exact_hashes() {
        let reported = body("a.py", 1, "f", "same", "one", &[]);
        let group = vec![
            reported.clone(),
            body("b.py", 1, "g", "same", "one", &[]),
            body("c.py", 1, "h", "same", "two", &[]),
        ];
        let counterparts = distinct_counterparts(&reported, &group);
        assert_eq!(counterparts.len(), 1);
        assert_eq!(counterparts[0].path, "c.py");
    }

    #[test]
    fn hashes_are_stable_sha256_hex() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(hash_parts(&["a".to_string(), "b".to_string()]), sha256_hex(b"a\0b"));
    }
}
