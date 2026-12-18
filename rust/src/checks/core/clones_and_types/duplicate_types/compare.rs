use std::collections::{BTreeMap, BTreeSet};

use rustc_hash::{FxHashMap, FxHashSet};

use crate::imports::repository::files::path_suffix;

use super::{ExtractedType, MIN_RENAMED_FIELDS};
use crate::reports::findings::{Finding, Severity};

pub const CHECK_ID: &str = "STR-23";
pub const TS_SUFFIXES: &[&str] = &[".ts", ".tsx", ".mts", ".cts"];
pub const DECLARATION_ENDINGS: &[&str] = &[".d.ts", ".d.mts", ".d.cts"];
pub const JACCARD_THRESHOLD: f64 = 0.75;
const EXEMPT_NAMES: &str = "props state options config settings params result response request error payload event action context metadata filters query row item node";
const EXEMPT_SUFFIXES: &str = "props state context contextvalue options config settings args params";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Ecosystem {
    Python,
    TypeScript,
    Rust,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeRecord {
    pub path: String,
    pub line: usize,
    pub name: String,
    pub fields: BTreeSet<String>,
    pub bases: BTreeSet<String>,
    pub ecosystem: Ecosystem,
    pub root: String,
}

type Features = FxHashMap<String, Option<String>>;
type Checked = FxHashSet<String>;

pub(super) fn suffix_ecosystem(path: &str) -> Option<Ecosystem> {
    let lowered = path.to_ascii_lowercase();
    if DECLARATION_ENDINGS.iter().any(|ending| lowered.ends_with(ending)) || lowered.contains(".stories.") {
        return None;
    }
    match path_suffix(&lowered) {
        ".py" => Some(Ecosystem::Python),
        suffix if TS_SUFFIXES.contains(&suffix) => Some(Ecosystem::TypeScript),
        ".rs" => Some(Ecosystem::Rust),
        _ => None,
    }
}

fn is_exempt_name(name: &str) -> bool {
    let lowered = name.trim_start_matches('_').to_lowercase();
    EXEMPT_NAMES.split(' ').any(|candidate| candidate == lowered.as_str())
        || EXEMPT_SUFFIXES.split(' ').any(|suffix| lowered.ends_with(suffix))
}

pub(super) fn raw_records(path: &str, ecosystem: Ecosystem, raw: Vec<ExtractedType>) -> Vec<TypeRecord> {
    raw.into_iter()
        .filter(|record| !is_exempt_name(&record.name))
        .map(|record| TypeRecord {
            path: path.to_string(),
            line: record.line,
            name: record.name,
            fields: record.fields,
            bases: record.bases,
            ecosystem,
            root: String::new(),
        })
        .collect()
}

fn union_find_groups(count: usize, edges: &[(usize, usize)]) -> Vec<Vec<usize>> {
    let mut parent: Vec<usize> = (0..count).collect();
    for (left, right) in edges {
        let mut left_root = *left;
        while parent[left_root] != left_root {
            left_root = parent[left_root];
        }
        let mut right_root = *right;
        while parent[right_root] != right_root {
            right_root = parent[right_root];
        }
        parent[right_root] = left_root;
    }
    let mut buckets: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for index in 0..count {
        let mut root = index;
        while parent[root] != root {
            root = parent[root];
        }
        buckets.entry(root).or_default().push(index);
    }
    buckets.into_values().filter(|members| members.len() > 1).collect()
}

fn is_duplicate_pair(left: &TypeRecord, right: &TypeRecord, features: &Features, exact: bool) -> bool {
    let differ = matches!(
        (features.get(&left.path), features.get(&right.path)),
        (Some(Some(left)), Some(Some(right))) if left != right
    );
    if left.path == right.path || left.bases != right.bases || differ {
        return false;
    }
    if exact {
        return true;
    }
    let intersection = left.fields.intersection(&right.fields).count() as f64;
    let union = left.fields.union(&right.fields).count() as f64;
    union > 0.0 && intersection / union >= JACCARD_THRESHOLD
}

fn duplicate_edges<K>(
    records: &[TypeRecord],
    buckets: &BTreeMap<K, Vec<usize>>,
    features: &Features,
    exact: bool,
) -> Vec<(usize, usize)> {
    let duplicates = |bucket: &[usize], position: usize| {
        bucket[position + 1..]
            .iter()
            .filter(|right| is_duplicate_pair(&records[bucket[position]], &records[**right], features, exact))
            .map(|right| (bucket[position], *right))
            .collect::<Vec<_>>()
    };
    let mut edges = Vec::new();
    for bucket in buckets.values().filter(|bucket| bucket.len() > 1) {
        edges.extend((0..bucket.len()).flat_map(|position| duplicates(bucket, position)));
    }
    edges
}

fn duplicate_groups(records: &[TypeRecord], features: &Features) -> Vec<Vec<TypeRecord>> {
    let mut names: BTreeMap<(Ecosystem, String, String), Vec<usize>> = BTreeMap::new();
    let mut fields: BTreeMap<(Ecosystem, String, BTreeSet<String>), Vec<usize>> = BTreeMap::new();
    for (index, record) in records.iter().enumerate() {
        let root = record.root.clone();
        names
            .entry((record.ecosystem, root.clone(), record.name.to_lowercase()))
            .or_default()
            .push(index);
        if record.fields.len() >= MIN_RENAMED_FIELDS {
            fields
                .entry((record.ecosystem, root, record.fields.clone()))
                .or_default()
                .push(index);
        }
    }
    let mut edges = duplicate_edges(records, &names, features, false);
    edges.extend(duplicate_edges(records, &fields, features, true));
    union_find_groups(records.len(), &edges)
        .into_iter()
        .map(|members| {
            let mut group: Vec<TypeRecord> = members.into_iter().map(|index| records[index].clone()).collect();
            group.sort_by_key(|record| (record.path.clone(), record.line, record.name.clone()));
            group
        })
        .collect()
}

fn group_finding(group: &[TypeRecord], checked: &Checked) -> Option<Finding> {
    let reported = group.iter().find(|record| checked.contains(&record.path))?;
    let others = group
        .iter()
        .filter(|record| record.path != reported.path)
        .map(|record| format!("{} at {}:{}", record.name, record.path, record.line))
        .collect::<Vec<_>>()
        .join(", ");
    Some(Finding::code(
        reported.path.clone(),
        reported.line,
        CHECK_ID,
        Severity::Warning,
        format!(
            "type {} duplicates {others}; consolidate into one shared definition",
            reported.name
        ),
    ))
}

fn finding_key(finding: &Finding) -> (&str, usize, &str, &str) {
    (
        &finding.path,
        finding.line,
        finding.check_id.as_str(),
        finding.message.as_str(),
    )
}

pub(super) fn findings_for_records(records: Vec<TypeRecord>, paths: &[String], checked: &Checked) -> Vec<Finding> {
    let record_paths = records.iter().map(|record| record.path.clone()).collect::<Vec<_>>();
    let features = super::super::contract_features::isolated_features(paths, &record_paths);
    let mut findings: Vec<Finding> = duplicate_groups(&records, &features)
        .iter()
        .filter_map(|group| group_finding(group, checked))
        .collect();
    findings.sort_by(|left, right| finding_key(left).cmp(&finding_key(right)));
    findings
}
