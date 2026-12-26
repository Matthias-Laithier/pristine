mod decode;
mod delta;
mod encode;
mod findings;
mod format;
mod sidecar;
mod strings;

use std::collections::hash_map::Entry;
use std::path::Path;

use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use super::entries::{CacheEntry, FactsMap, StatSignature};
use super::store::{ENTRY_LIMIT, PARALLEL_MINIMUM, STORE_VERSION, StoreState, read_store, store_signature};

use self::decode::{OwnedLightEntry, expand_valid_light_entry};
pub(super) use self::delta::{LoadedDelta, read_delta};
pub(super) use self::encode::{encode_delta, next_generation, write_entries};
use self::format::CompactStore;
pub(super) use self::sidecar::read_facts;
use self::strings::StringArena;

pub(super) struct LoadedCache {
    pub(super) entries: FxHashMap<String, CacheEntry>,
    pub(super) facts: FactsMap,
    pub(super) base_signature: StatSignature,
    pub(super) delta_signature: Option<StatSignature>,
    pub(super) base_generation: [u8; 16],
    pub(super) base_entry_count: usize,
    pub(super) delta_upserts: FxHashSet<String>,
    pub(super) delta_deletes: FxHashSet<String>,
}

impl LoadedCache {
    pub(super) fn into_parts(self) -> (FxHashMap<String, CacheEntry>, FactsMap, StoreState) {
        let state = StoreState {
            base_signature: Some(self.base_signature),
            delta_signature: self.delta_signature,
            base_generation: Some(self.base_generation),
            base_entry_count: self.base_entry_count,
            delta_upserts: self.delta_upserts,
            delta_deletes: self.delta_deletes,
        };
        (self.entries, self.facts, state)
    }
}

type OwnedStore = CompactStore<String, OwnedLightEntry>;

pub(super) fn read_entries(store_path: &Path, fingerprint: &str) -> Option<LoadedCache> {
    let (store, base_signature): (OwnedStore, StatSignature) = read_store(store_path)?;
    let base_generation = store.generation;
    let mut entries = expand(store, fingerprint)?;
    let mut facts = FactsMap::default();
    let base_entry_count = entries.len();
    let applied = delta::apply_optional_delta(store_path, base_generation, fingerprint, &mut entries, &mut facts)?;
    if store_signature(store_path) != Some(base_signature) {
        return None;
    }
    Some(LoadedCache {
        entries,
        facts,
        base_signature,
        delta_signature: applied.signature,
        base_generation,
        base_entry_count,
        delta_upserts: applied.upsert_keys,
        delta_deletes: applied.delete_keys,
    })
}

fn expand(store: OwnedStore, fingerprint: &str) -> Option<FxHashMap<String, CacheEntry>> {
    if store.version != STORE_VERSION
        || store.toolchain_fingerprint != fingerprint
        || store.entries.len() > ENTRY_LIMIT
        || !store.strings.is_valid()
    {
        return None;
    }
    let count = store.entries.len();
    let expanded = expand_all(store.entries, &store.strings)?;
    collect_expanded(expanded, count)
}

fn expand_all(entries: Vec<OwnedLightEntry>, strings: &StringArena) -> Option<Vec<CacheEntry>> {
    if entries.len() >= PARALLEL_MINIMUM {
        entries
            .into_par_iter()
            .map(|entry| expand_valid_light_entry(entry, strings))
            .collect()
    } else {
        entries
            .into_iter()
            .map(|entry| expand_valid_light_entry(entry, strings))
            .collect()
    }
}

fn collect_expanded(expanded: Vec<CacheEntry>, count: usize) -> Option<FxHashMap<String, CacheEntry>> {
    let mut entries = FxHashMap::with_capacity_and_hasher(count, Default::default());
    for entry in expanded {
        let Entry::Vacant(slot) = entries.entry(entry.key.path.clone()) else {
            return None;
        };
        slot.insert(entry);
    }
    Some(entries)
}
