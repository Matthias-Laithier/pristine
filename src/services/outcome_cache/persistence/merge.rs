use std::path::Path;

use rustc_hash::{FxHashMap, FxHashSet};

use super::super::OutcomeCache;
use super::super::entries::{CacheEntry, FactsMap, StatSignature, record_facts};
use super::super::store::{ENTRY_LIMIT, store_signature};

impl OutcomeCache {
    pub(super) fn reconcile_on_disk(&mut self, delta_path: &Path) {
        if self.dirty_keys.is_empty() {
            return;
        }
        let current_base = store_signature(&self.store_path);
        if current_base != self.store_state.base_signature {
            self.merge_full_on_disk();
            return;
        }
        let current_delta = store_signature(delta_path);
        if current_delta != self.store_state.delta_signature {
            self.merge_delta_on_disk(delta_path, current_delta);
        }
    }

    fn merge_full_on_disk(&mut self) {
        let Some(loaded) = super::super::compact::read_entries(&self.store_path, &self.toolchain_fingerprint) else {
            self.entries.retain(|key, _| self.dirty_keys.contains(key));
            self.facts.retain(|key, _| self.dirty_keys.contains(key));
            self.store_state.clear();
            self.reset_base_facts(true);
            return;
        };
        let (mut disk_entries, mut disk_facts, state) = loaded.into_parts();
        for path in &self.dirty_keys {
            if let Some(entry) = self.entries.remove(path) {
                record_facts(&mut disk_facts, path, self.facts.remove(path));
                disk_entries.insert(path.clone(), entry);
            } else {
                disk_entries.remove(path);
                disk_facts.remove(path);
            }
        }
        let evicted = trim_to_limit(&mut disk_entries, &mut disk_facts, &self.dirty_keys);
        self.dirty_keys.extend(evicted);
        self.entries = disk_entries;
        self.facts = disk_facts;
        self.store_state = state;
        self.reset_base_facts(self.store_state.base_generation.is_none());
    }

    fn merge_delta_on_disk(&mut self, delta_path: &Path, current_delta: Option<StatSignature>) {
        let (Some(base_generation), Some(_)) = (self.store_state.base_generation, current_delta) else {
            self.ensure_facts_loaded();
            self.store_state.clear();
            return;
        };
        let Some(disk_delta) =
            super::super::compact::read_delta(delta_path, base_generation, &self.toolchain_fingerprint)
        else {
            self.ensure_facts_loaded();
            self.store_state.clear();
            return;
        };
        self.apply_disk_delta(disk_delta);
    }

    fn apply_disk_delta(&mut self, disk_delta: super::super::compact::LoadedDelta) {
        for path in &disk_delta.deletes {
            if !self.dirty_keys.contains(path) {
                self.entries.remove(path);
                self.facts.remove(path);
            }
        }
        let mut upsert_keys = FxHashSet::with_capacity_and_hasher(disk_delta.upserts.len(), Default::default());
        for (path, (entry, checked_facts)) in disk_delta.upserts {
            upsert_keys.insert(path.clone());
            if !self.dirty_keys.contains(&path) {
                record_facts(&mut self.facts, &path, checked_facts);
                self.entries.insert(path, entry);
            }
        }
        let evicted = trim_to_limit(&mut self.entries, &mut self.facts, &self.dirty_keys);
        self.dirty_keys.extend(evicted);
        self.store_state.delta_signature = Some(disk_delta.signature);
        self.store_state.delta_upserts = upsert_keys;
        self.store_state.delta_deletes = disk_delta.deletes;
    }
}

fn trim_to_limit(
    entries: &mut FxHashMap<String, CacheEntry>,
    facts: &mut FactsMap,
    protected: &FxHashSet<String>,
) -> Vec<String> {
    let mut evicted = Vec::new();
    while entries.len() > ENTRY_LIMIT {
        let victim = entries
            .keys()
            .find(|key| !protected.contains(*key))
            .or_else(|| entries.keys().next())
            .cloned();
        let Some(victim) = victim else {
            break;
        };
        entries.remove(&victim);
        facts.remove(&victim);
        evicted.push(victim);
    }
    evicted
}
