mod findings;

use std::path::Path;

use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

use super::entries::{CacheEntry, CacheKey, CheckedFacts, FactsMap, LightOutcome, StatSignature};
use super::stats::is_valid_key;
use super::store::{ENTRY_LIMIT, STORE_VERSION, StringArena, StringInterner, read_store, write_store};

use self::findings::{CompactFinding, compact_finding, expand_finding};

pub(super) type LoadedStore = (FxHashMap<String, CacheEntry>, FactsMap);
type ExpandedEntry = (CacheEntry, Option<CheckedFacts>);
type ExpandedLight = (LightOutcome, Option<CheckedFacts>);

#[derive(Serialize, Deserialize)]
struct CompactStore {
    version: u32,
    toolchain_fingerprint: String,
    strings: StringArena,
    entries: Vec<CompactEntry>,
}

#[derive(Serialize, Deserialize)]
struct CompactEntry {
    path: String,
    contract_hash: [u8; 32],
    signature: StatSignature,
    content_hash: [u8; 32],
    light: CompactLight,
}

#[derive(Serialize, Deserialize)]
enum CompactLight {
    Checked(Vec<CompactFinding>, Box<CheckedFacts>),
    Unchecked(u32),
    Unsupported(u32),
    Skipped(u32),
}

pub(super) fn read_entries(store_path: &Path, fingerprint: &str) -> Option<LoadedStore> {
    let store: CompactStore = read_store(store_path)?;
    expand(store, fingerprint)
}

pub(super) fn write_entries(
    path: &Path,
    entries: &FxHashMap<String, CacheEntry>,
    facts: &FactsMap,
    fingerprint: &str,
) -> std::io::Result<()> {
    let store = compact(entries, facts, fingerprint)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "string arena overflow"))?;
    write_store(path, &store)
}

fn compact(entries: &FxHashMap<String, CacheEntry>, facts: &FactsMap, fingerprint: &str) -> Option<CompactStore> {
    let mut strings = StringInterner::default();
    for check_id in check_ids(entries) {
        strings.intern(check_id);
    }
    let mut stored: Vec<CompactEntry> = Vec::with_capacity(entries.len());
    for entry in entries.values() {
        let Some(compacted) = compact_entry(entry, facts, &mut strings)? else {
            continue;
        };
        stored.push(compacted);
    }
    Some(CompactStore {
        version: STORE_VERSION,
        toolchain_fingerprint: fingerprint.to_string(),
        strings: StringArena::pack(strings.into_values())?,
        entries: stored,
    })
}

fn check_ids(entries: &FxHashMap<String, CacheEntry>) -> impl Iterator<Item = &str> {
    let collected = entries.values().filter_map(|entry| match &entry.light {
        LightOutcome::Checked(findings) => Some(findings.as_slice()),
        _ => None,
    });
    collected.flatten().map(|finding| finding.check_id.as_str())
}

fn compact_entry(entry: &CacheEntry, facts: &FactsMap, strings: &mut StringInterner) -> Option<Option<CompactEntry>> {
    let path = entry.key.path.as_str();
    let Some(light) = compact_light(&entry.light, path, facts, strings)? else {
        return Some(None);
    };
    Some(Some(CompactEntry {
        path: entry.key.path.clone(),
        contract_hash: entry.key.contract_hash,
        signature: entry.key.signature,
        content_hash: entry.key.content_hash,
        light,
    }))
}

fn compact_light(
    light: &LightOutcome,
    path: &str,
    facts: &FactsMap,
    strings: &mut StringInterner,
) -> Option<Option<CompactLight>> {
    Some(match light {
        LightOutcome::Checked(findings) => {
            let Some(checked_facts) = facts.get(path) else {
                return Some(None);
            };
            let stored = findings.iter().map(|finding| compact_finding(finding, path, strings));
            Some(CompactLight::Checked(
                stored.collect::<Option<Vec<_>>>()?,
                Box::new(checked_facts.clone()),
            ))
        }
        LightOutcome::Unchecked(_) => return Some(None),
        LightOutcome::Unsupported(reason) => Some(CompactLight::Unsupported(strings.intern(reason))),
        LightOutcome::Skipped(reason) => Some(CompactLight::Skipped(strings.intern(reason))),
    })
}

fn expand(store: CompactStore, fingerprint: &str) -> Option<LoadedStore> {
    if store.version != STORE_VERSION
        || store.toolchain_fingerprint != fingerprint
        || store.entries.len() > ENTRY_LIMIT
        || !store.strings.is_valid()
    {
        return None;
    }
    let mut entries = FxHashMap::default();
    let mut facts = FxHashMap::default();
    entries.reserve(store.entries.len());
    for entry in store.entries {
        if !is_valid_key(&entry.path) || entries.contains_key(&entry.path) {
            return None;
        }
        let (expanded, checked_facts) = expand_entry(entry, fingerprint, &store.strings)?;
        if let Some(checked_facts) = checked_facts {
            facts.insert(expanded.key.path.clone(), checked_facts);
        }
        entries.insert(expanded.key.path.clone(), expanded);
    }
    Some((entries, facts))
}

fn expand_entry(entry: CompactEntry, fingerprint: &str, strings: &StringArena) -> Option<ExpandedEntry> {
    let (light, facts) = expand_light(entry.light, &entry.path, strings)?;
    let key = CacheKey {
        path: entry.path,
        contract_hash: entry.contract_hash,
        signature: entry.signature,
        content_hash: entry.content_hash,
        toolchain_fingerprint: fingerprint.to_string(),
    };
    Some((CacheEntry { key, light }, facts))
}

fn expand_light(light: CompactLight, path: &str, strings: &StringArena) -> Option<ExpandedLight> {
    Some(match light {
        CompactLight::Checked(findings, facts) => {
            let expanded = findings
                .into_iter()
                .map(|finding| expand_finding(finding, path, strings));
            (
                LightOutcome::Checked(expanded.collect::<Option<Vec<_>>>()?),
                Some(*facts),
            )
        }
        CompactLight::Unchecked(_) => return None,
        CompactLight::Unsupported(position) => (LightOutcome::Unsupported(strings.value(position)?.to_string()), None),
        CompactLight::Skipped(position) => (LightOutcome::Skipped(strings.value(position)?.to_string()), None),
    })
}
