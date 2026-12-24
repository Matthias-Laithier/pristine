use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use rustc_hash::{FxHashMap, FxHashSet};

use super::super::entries::{CacheEntry, CheckedFacts, FactsMap, LightOutcome};
use super::super::store::{STORE_VERSION, encode_store, write_store};
use super::findings::compact_finding;
use super::format::{BorrowedLightEntry, CompactDelta, CompactEntry, CompactLight, CompactStore};
use super::sidecar::{compact_light_entry, write_facts};
use super::strings::StringInterner;

type BorrowedEntry<'a> = CompactEntry<&'a str, CompactLight<&'a CheckedFacts>>;
type BorrowedStore<'a> = CompactStore<&'a str, BorrowedLightEntry<'a>>;
type BorrowedDelta<'a> = CompactDelta<&'a str, BorrowedEntry<'a>>;

static GENERATION_COUNTER: AtomicU64 = AtomicU64::new(0);

pub(in super::super) fn next_generation(store_path: &Path, entry_count: usize) -> [u8; 16] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"pristine-outcome-cache-gen-v1\0");
    hasher.update(&std::process::id().to_le_bytes());
    hasher.update(&GENERATION_COUNTER.fetch_add(1, Ordering::Relaxed).to_le_bytes());
    hasher.update(&entry_count.to_le_bytes());
    hasher.update(store_path.to_string_lossy().as_bytes());
    if let Ok(elapsed) = SystemTime::now().duration_since(UNIX_EPOCH) {
        hasher.update(&elapsed.as_nanos().to_le_bytes());
    }
    let digest = hasher.finalize();
    let mut generation = [0u8; 16];
    generation.copy_from_slice(&digest.as_bytes()[..16]);
    generation
}

pub(in super::super) fn write_entries(
    path: &Path,
    entries: &FxHashMap<String, CacheEntry>,
    facts: &FactsMap,
    fingerprint: &str,
    generation: [u8; 16],
    capacity_hint: usize,
) -> std::io::Result<usize> {
    let (store, sidecar) = compact(entries, facts, fingerprint, generation)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "string arena overflow"))?;
    let count = store.entries.len();
    write_facts(path, sidecar, fingerprint, generation)?;
    write_store(path, &store, capacity_hint)?;
    Ok(count)
}

pub(in super::super) fn encode_delta(
    entries: &FxHashMap<String, CacheEntry>,
    facts: &FactsMap,
    upsert_keys: &FxHashSet<String>,
    delete_keys: &FxHashSet<String>,
    fingerprint: &str,
    base_generation: [u8; 16],
    byte_limit: u64,
) -> Option<Vec<u8>> {
    let delta = compact_delta(entries, facts, upsert_keys, delete_keys, fingerprint, base_generation)?;
    encode_store(&delta, 0, byte_limit).ok()
}

fn compact<'a>(
    entries: &'a FxHashMap<String, CacheEntry>,
    facts: &'a FactsMap,
    fingerprint: &'a str,
    generation: [u8; 16],
) -> Option<(BorrowedStore<'a>, Vec<(&'a str, &'a CheckedFacts)>)> {
    let mut strings = StringInterner::default();
    for check_id in check_ids(entries.values()) {
        strings.intern(check_id);
    }
    let mut stored = Vec::with_capacity(entries.len());
    let mut sidecar = Vec::with_capacity(entries.len());
    for entry in entries.values() {
        let Some((compacted, fact)) = compact_light_entry(entry, facts, &mut strings)? else {
            continue;
        };
        if let Some(checked_facts) = fact {
            sidecar.push((entry.key.path.as_str(), checked_facts));
        }
        stored.push(compacted);
    }
    let store = CompactStore {
        version: STORE_VERSION,
        generation,
        toolchain_fingerprint: fingerprint,
        strings: strings.into_arena()?,
        entries: stored,
    };
    Some((store, sidecar))
}

fn compact_delta<'a>(
    entries: &'a FxHashMap<String, CacheEntry>,
    facts: &'a FactsMap,
    upsert_keys: &'a FxHashSet<String>,
    delete_keys: &'a FxHashSet<String>,
    fingerprint: &'a str,
    base_generation: [u8; 16],
) -> Option<BorrowedDelta<'a>> {
    let mut strings = StringInterner::default();
    let upserts = compact_selected_entries(entries, facts, upsert_keys, &mut strings)?;
    let deletes: Vec<&'a str> = delete_keys.iter().map(String::as_str).collect();
    Some(CompactDelta {
        version: STORE_VERSION,
        base_generation,
        toolchain_fingerprint: fingerprint,
        strings: strings.into_arena()?,
        upserts,
        deletes,
    })
}

fn compact_selected_entries<'a>(
    entries: &'a FxHashMap<String, CacheEntry>,
    facts: &'a FactsMap,
    upsert_keys: &'a FxHashSet<String>,
    strings: &mut StringInterner,
) -> Option<Vec<BorrowedEntry<'a>>> {
    let selected = upsert_keys.iter().filter_map(|path| entries.get(path));
    for check_id in check_ids(selected) {
        strings.intern(check_id);
    }
    let mut upserts = Vec::with_capacity(upsert_keys.len());
    for path in upsert_keys {
        let entry = entries.get(path)?;
        let compacted = compact_entry(entry, facts, strings)??;
        upserts.push(compacted);
    }
    Some(upserts)
}

fn check_ids<'a>(entries: impl Iterator<Item = &'a CacheEntry>) -> impl Iterator<Item = &'a str> {
    let collected = entries.filter_map(|entry| match &entry.light {
        LightOutcome::Checked(findings) => Some(findings.as_slice()),
        _ => None,
    });
    collected.flatten().map(|finding| finding.check_id.as_str())
}

fn compact_entry<'a>(
    entry: &'a CacheEntry,
    facts: &'a FactsMap,
    strings: &mut StringInterner,
) -> Option<Option<BorrowedEntry<'a>>> {
    let path = entry.key.path.as_str();
    let Some(light) = compact_light(&entry.light, path, facts, strings)? else {
        return Some(None);
    };
    Some(Some(CompactEntry {
        path,
        contract_hash: entry.key.contract_hash,
        signature: entry.key.signature,
        content_hash: entry.key.content_hash,
        recorded_ns: entry.recorded_ns,
        light,
    }))
}

fn compact_light<'a>(
    light: &'a LightOutcome,
    path: &str,
    facts: &'a FactsMap,
    strings: &mut StringInterner,
) -> Option<Option<CompactLight<&'a CheckedFacts>>> {
    Some(match light {
        LightOutcome::Checked(findings) => {
            let Some(checked_facts) = facts.get(path) else {
                return Some(None);
            };
            let stored = findings.iter().map(|finding| compact_finding(finding, path, strings));
            Some(CompactLight::Checked(
                stored.collect::<Option<Vec<_>>>()?,
                checked_facts,
            ))
        }
        LightOutcome::Unchecked(_) => return Some(None),
        LightOutcome::Unsupported(reason) => Some(CompactLight::Unsupported(strings.intern(reason))),
        LightOutcome::Skipped(reason) => Some(CompactLight::Skipped(strings.intern(reason))),
    })
}
