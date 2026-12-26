use std::collections::hash_map::Entry;
use std::path::Path;

use rustc_hash::FxHashMap;

use super::super::entries::{CacheEntry, CheckedFacts, FactsMap, LightOutcome, StatSignature};
use super::super::stats::is_valid_key;
use super::super::store::{ENTRY_LIMIT, STORE_VERSION, facts_store_path, read_store, store_signature, write_store};
use super::findings::compact_finding;
use super::format::{BorrowedLightEntry, CompactEntry, CompactFacts, CompactLight};
use super::strings::StringInterner;

type BorrowedFacts<'a> = CompactFacts<&'a str, &'a CheckedFacts>;
type OwnedFacts = CompactFacts<String, Box<CheckedFacts>>;

pub(super) fn compact_light_entry<'a>(
    entry: &'a CacheEntry,
    facts: &'a FactsMap,
    strings: &mut StringInterner,
) -> Option<Option<(BorrowedLightEntry<'a>, Option<&'a CheckedFacts>)>> {
    let path = entry.key.path.as_str();
    let Some((light, fact)) = compact_light_value(&entry.light, path, facts, strings)? else {
        return Some(None);
    };
    let compacted = CompactEntry {
        path,
        contract_hash: entry.key.contract_hash,
        signature: entry.key.signature,
        content_hash: entry.key.content_hash,
        recorded_ns: entry.recorded_ns,
        light,
    };
    Some(Some((compacted, fact)))
}

fn compact_light_value<'a>(
    light: &'a LightOutcome,
    path: &str,
    facts: &'a FactsMap,
    strings: &mut StringInterner,
) -> Option<Option<(CompactLight<()>, Option<&'a CheckedFacts>)>> {
    let pair = match light {
        LightOutcome::Checked(findings) => {
            let Some(checked_facts) = facts.get(path) else {
                return Some(None);
            };
            let stored = findings.iter().map(|f| compact_finding(f, path, strings));
            (
                CompactLight::Checked(stored.collect::<Option<Vec<_>>>()?, ()),
                Some(checked_facts),
            )
        }
        LightOutcome::Unchecked(_) => return Some(None),
        LightOutcome::Unsupported(reason) => (CompactLight::Unsupported(strings.intern(reason)), None),
        LightOutcome::Skipped(reason) => (CompactLight::Skipped(strings.intern(reason)), None),
    };
    Some(Some(pair))
}

pub(super) fn write_facts(
    store_path: &Path,
    facts: Vec<(&str, &CheckedFacts)>,
    fingerprint: &str,
    base_generation: [u8; 16],
) -> std::io::Result<()> {
    let payload = BorrowedFacts {
        version: STORE_VERSION,
        base_generation,
        toolchain_fingerprint: fingerprint,
        facts,
    };
    write_store(&facts_store_path(store_path), &payload, 0)
}

pub(in super::super) fn read_facts(
    store_path: &Path,
    base_generation: [u8; 16],
    base_signature: StatSignature,
    fingerprint: &str,
) -> Option<FactsMap> {
    if store_signature(store_path) != Some(base_signature) {
        return None;
    }
    let (raw, _): (OwnedFacts, StatSignature) = read_store(&facts_store_path(store_path))?;
    if raw.version != STORE_VERSION
        || raw.base_generation != base_generation
        || raw.toolchain_fingerprint != fingerprint
        || raw.facts.len() > ENTRY_LIMIT
    {
        return None;
    }
    let map = collect_facts(raw.facts)?;
    (store_signature(store_path) == Some(base_signature)).then_some(map)
}

fn collect_facts(raw: Vec<(String, Box<CheckedFacts>)>) -> Option<FactsMap> {
    let mut map = FxHashMap::with_capacity_and_hasher(raw.len(), Default::default());
    for (path, fact) in raw {
        if !is_valid_key(&path) {
            return None;
        }
        let Entry::Vacant(slot) = map.entry(path) else {
            return None;
        };
        slot.insert(*fact);
    }
    Some(map)
}
