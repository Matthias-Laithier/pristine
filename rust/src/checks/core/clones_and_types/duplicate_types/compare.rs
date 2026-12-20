use std::collections::BTreeSet;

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

pub(crate) fn suffix_ecosystem(path: &str) -> Option<Ecosystem> {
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

pub(crate) fn raw_records(path: &str, ecosystem: Ecosystem, raw: Vec<ExtractedType>) -> Vec<TypeRecord> {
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

fn find_root(parent: &mut [usize], mut node: usize) -> usize {
    while parent[node] != node {
        parent[node] = parent[parent[node]];
        node = parent[node];
    }
    node
}

fn union_find_groups(count: usize, edges: &[(usize, usize)]) -> Vec<Vec<usize>> {
    let mut parent: Vec<usize> = (0..count).collect();
    let mut rank = vec![0u8; count];
    for &(left, right) in edges {
        let (mut a, mut b) = (find_root(&mut parent, left), find_root(&mut parent, right));
        if a == b {
            continue;
        }
        if rank[a] < rank[b] {
            std::mem::swap(&mut a, &mut b);
        }
        parent[b] = a;
        rank[a] = rank[a].saturating_add(u8::from(rank[a] == rank[b]));
    }
    let mut buckets: FxHashMap<usize, Vec<usize>> = FxHashMap::default();
    for index in 0..count {
        buckets.entry(find_root(&mut parent, index)).or_default().push(index);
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

fn bucket_pairs<'a>(
    records: &'a [TypeRecord],
    bucket: &'a [usize],
    features: &'a Features,
    exact: bool,
) -> impl Iterator<Item = (usize, usize)> + 'a {
    bucket.iter().enumerate().flat_map(move |(pos, &left)| {
        bucket[pos + 1..]
            .iter()
            .copied()
            .filter(move |&right| is_duplicate_pair(&records[left], &records[right], features, exact))
            .map(move |right| (left, right))
    })
}

fn sorted_group(records: &[TypeRecord], members: Vec<usize>) -> Vec<TypeRecord> {
    let mut group: Vec<TypeRecord> = members.into_iter().map(|index| records[index].clone()).collect();
    group.sort_by(|left, right| (&left.path, left.line, &left.name).cmp(&(&right.path, right.line, &right.name)));
    group
}

fn duplicate_groups(records: &[TypeRecord], features: &Features) -> Vec<Vec<TypeRecord>> {
    let mut names: FxHashMap<(Ecosystem, &str, String), Vec<usize>> = FxHashMap::default();
    let mut fields: FxHashMap<(Ecosystem, &str, &BTreeSet<String>), Vec<usize>> = FxHashMap::default();
    for (index, record) in records.iter().enumerate() {
        names
            .entry((record.ecosystem, record.root.as_str(), record.name.to_lowercase()))
            .or_default()
            .push(index);
        if record.fields.len() >= MIN_RENAMED_FIELDS {
            fields
                .entry((record.ecosystem, record.root.as_str(), &record.fields))
                .or_default()
                .push(index);
        }
    }
    let mut edges = Vec::new();
    for bucket in names.values().filter(|bucket| bucket.len() > 1) {
        edges.extend(bucket_pairs(records, bucket, features, false));
    }
    for bucket in fields.values().filter(|bucket| bucket.len() > 1) {
        edges.extend(bucket_pairs(records, bucket, features, true));
    }
    union_find_groups(records.len(), &edges)
        .into_iter()
        .map(|members| sorted_group(records, members))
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
    (&finding.path, finding.line, &finding.check_id, &finding.message)
}

pub(crate) fn findings_for_records(records: Vec<TypeRecord>, paths: &[String], checked: &Checked) -> Vec<Finding> {
    let unique: FxHashSet<&str> = records.iter().map(|record| record.path.as_str()).collect();
    let record_paths: Vec<String> = unique.into_iter().map(str::to_string).collect();
    let features = super::super::contract_features::isolated_features(paths, &record_paths);
    let mut findings: Vec<Finding> = duplicate_groups(&records, &features)
        .iter()
        .filter_map(|group| group_finding(group, checked))
        .collect();
    findings.sort_by(|left, right| finding_key(left).cmp(&finding_key(right)));
    findings
}
