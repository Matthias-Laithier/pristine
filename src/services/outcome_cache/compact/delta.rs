use std::collections::hash_map::Entry;
use std::path::Path;

use rustc_hash::{FxHashMap, FxHashSet};

use super::super::entries::{CacheEntry, FactsMap, StatSignature};
use super::super::stats::is_valid_key;
use super::super::store::{
    DELTA_BYTE_LIMIT, DELTA_ENTRY_LIMIT, ENTRY_LIMIT, STORE_VERSION, delta_store_path, read_store_limited,
};
use super::decode::{ExpandedEntry, OwnedEntry, expand_valid_entry};
use super::format::CompactDelta;
use super::strings::StringArena;

type OwnedDelta = CompactDelta<String, OwnedEntry>;
pub(in super::super) type DeltaUpserts = FxHashMap<String, ExpandedEntry>;

pub(in super::super) struct LoadedDelta {
    pub(in super::super) upserts: DeltaUpserts,
    pub(in super::super) deletes: FxHashSet<String>,
    pub(in super::super) signature: StatSignature,
}

pub(super) struct AppliedDelta {
    pub(super) signature: Option<StatSignature>,
    pub(super) upsert_keys: FxHashSet<String>,
    pub(super) delete_keys: FxHashSet<String>,
}

pub(in super::super) fn read_delta(
    delta_path: &Path,
    base_generation: [u8; 16],
    fingerprint: &str,
) -> Option<LoadedDelta> {
    let (raw, signature): (OwnedDelta, StatSignature) = read_store_limited(delta_path, DELTA_BYTE_LIMIT).ok()??;
    expand_delta(raw, base_generation, fingerprint, signature)
}

pub(super) fn apply_optional_delta(
    store_path: &Path,
    base_generation: [u8; 16],
    fingerprint: &str,
    entries: &mut FxHashMap<String, CacheEntry>,
    facts: &mut FactsMap,
) -> Option<AppliedDelta> {
    let delta_path = delta_store_path(store_path);
    let Some((raw, signature)) = read_store_limited::<OwnedDelta>(&delta_path, DELTA_BYTE_LIMIT).ok()? else {
        return Some(AppliedDelta {
            signature: None,
            upsert_keys: FxHashSet::default(),
            delete_keys: FxHashSet::default(),
        });
    };
    let loaded = expand_delta(raw, base_generation, fingerprint, signature)?;
    apply_loaded_delta(loaded, entries, facts)
}

fn apply_loaded_delta(
    loaded: LoadedDelta,
    entries: &mut FxHashMap<String, CacheEntry>,
    facts: &mut FactsMap,
) -> Option<AppliedDelta> {
    for deleted in &loaded.deletes {
        entries.remove(deleted);
        facts.remove(deleted);
    }
    let mut upsert_keys = FxHashSet::with_capacity_and_hasher(loaded.upserts.len(), Default::default());
    for (path, (entry, checked_facts)) in loaded.upserts {
        match checked_facts {
            Some(checked_facts) => {
                facts.insert(path.clone(), checked_facts);
            }
            None => {
                facts.remove(&path);
            }
        }
        entries.insert(path.clone(), entry);
        upsert_keys.insert(path);
    }
    (entries.len() <= ENTRY_LIMIT).then_some(AppliedDelta {
        signature: Some(loaded.signature),
        upsert_keys,
        delete_keys: loaded.deletes,
    })
}

fn expand_delta(
    delta: OwnedDelta,
    base_generation: [u8; 16],
    fingerprint: &str,
    signature: StatSignature,
) -> Option<LoadedDelta> {
    let ops = delta.upserts.len().saturating_add(delta.deletes.len());
    if delta.version != STORE_VERSION
        || delta.base_generation != base_generation
        || delta.toolchain_fingerprint != fingerprint
        || ops > DELTA_ENTRY_LIMIT
        || !delta.strings.is_valid()
    {
        return None;
    }
    let deletes = collect_deletes(delta.deletes)?;
    let upserts = collect_upserts(delta.upserts, &deletes, &delta.strings)?;
    Some(LoadedDelta {
        upserts,
        deletes,
        signature,
    })
}

fn collect_deletes(raw_deletes: Vec<String>) -> Option<FxHashSet<String>> {
    let mut deletes = FxHashSet::with_capacity_and_hasher(raw_deletes.len(), Default::default());
    for path in raw_deletes {
        if !is_valid_key(&path) || !deletes.insert(path) {
            return None;
        }
    }
    Some(deletes)
}

fn collect_upserts(
    raw_upserts: Vec<OwnedEntry>,
    deletes: &FxHashSet<String>,
    strings: &StringArena,
) -> Option<DeltaUpserts> {
    let mut upserts: DeltaUpserts = FxHashMap::with_capacity_and_hasher(raw_upserts.len(), Default::default());
    for raw_entry in raw_upserts {
        let (entry, checked_facts) = expand_valid_entry(raw_entry, strings)?;
        let path = entry.key.path.clone();
        if deletes.contains(&path) {
            return None;
        }
        let Entry::Vacant(slot) = upserts.entry(path) else {
            return None;
        };
        slot.insert((entry, checked_facts));
    }
    Some(upserts)
}
