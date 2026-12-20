use std::collections::BTreeSet;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::checks::core::clones_and_types::duplicate_types::{
    MIN_RENAMED_FIELDS, PY_MANIFESTS, RUST_MANIFESTS, TS_MANIFESTS,
    compare::{Ecosystem, TypeRecord, suffix_ecosystem},
};
use crate::imports::repository::roots::{RootCaches, nearest_manifest_root_with};

pub(super) fn active_ecosystems(checked: &FxHashSet<String>) -> [bool; 3] {
    let mut active = [false; 3];
    for path in checked {
        match suffix_ecosystem(path) {
            Some(Ecosystem::Python) => active[0] = true,
            Some(Ecosystem::TypeScript) => active[1] = true,
            Some(Ecosystem::Rust) => active[2] = true,
            None => {}
        }
    }
    active
}

pub(super) fn is_active(ecosystem: Ecosystem, active: [bool; 3]) -> bool {
    match ecosystem {
        Ecosystem::Python => active[0],
        Ecosystem::TypeScript => active[1],
        Ecosystem::Rust => active[2],
    }
}

fn manifests_for(ecosystem: Ecosystem) -> &'static [&'static str] {
    match ecosystem {
        Ecosystem::Python => PY_MANIFESTS,
        Ecosystem::TypeScript => TS_MANIFESTS,
        Ecosystem::Rust => RUST_MANIFESTS,
    }
}

fn mark_path<'a, K: std::hash::Hash + Eq>(map: &mut FxHashMap<K, Option<&'a str>>, key: K, path: &'a str) {
    map.entry(key)
        .and_modify(|slot| {
            if let Some(first) = *slot
                && first != path
            {
                *slot = None;
            }
        })
        .or_insert(Some(path));
}

pub(super) fn prune_unique_records(records: Vec<TypeRecord>) -> Vec<TypeRecord> {
    if records.len() < 2 {
        return Vec::new();
    }
    let mut by_name: FxHashMap<(Ecosystem, String), Option<&str>> = FxHashMap::default();
    let mut by_fields: FxHashMap<(Ecosystem, &BTreeSet<String>), Option<&str>> = FxHashMap::default();
    for record in &records {
        mark_path(
            &mut by_name,
            (record.ecosystem, record.name.to_lowercase()),
            &record.path,
        );
        if record.fields.len() >= MIN_RENAMED_FIELDS {
            mark_path(&mut by_fields, (record.ecosystem, &record.fields), &record.path);
        }
    }
    let keep: Vec<bool> = records
        .iter()
        .map(|record| {
            by_name.get(&(record.ecosystem, record.name.to_lowercase())) == Some(&None)
                || (record.fields.len() >= MIN_RENAMED_FIELDS
                    && by_fields.get(&(record.ecosystem, &record.fields)) == Some(&None))
        })
        .collect();
    records
        .into_iter()
        .zip(keep)
        .filter_map(|(record, kept)| kept.then_some(record))
        .collect()
}

pub(super) fn resolve_record_roots(mut records: Vec<TypeRecord>) -> Vec<TypeRecord> {
    let unique: Vec<(String, Ecosystem)> = records
        .iter()
        .map(|record| (record.path.as_str(), record.ecosystem))
        .collect::<FxHashSet<_>>()
        .into_iter()
        .map(|(path, ecosystem)| (path.to_string(), ecosystem))
        .collect();
    let mut caches = RootCaches::default();
    let resolved: FxHashMap<(&str, Ecosystem), String> = unique
        .iter()
        .map(|(path, ecosystem)| {
            let root = nearest_manifest_root_with(path, manifests_for(*ecosystem), Some(&mut caches));
            ((path.as_str(), *ecosystem), root)
        })
        .collect();
    for record in &mut records {
        if let Some(root) = resolved.get(&(record.path.as_str(), record.ecosystem)) {
            record.root = root.clone();
        }
    }
    records
}
