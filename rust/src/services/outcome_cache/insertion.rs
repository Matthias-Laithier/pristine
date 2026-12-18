use std::fs;
use std::path::Path;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::files::paths::with_discovered_file_stats;
use crate::reports::outcomes::Outcome;

use super::OutcomeCache;
use super::entries::{CacheEntry, CacheKey, CheckedFacts, FactsMap, StatSignature, split};
use super::stats::{file_stat_signature, hash_file, is_valid_key, resolve_path};
use super::store::{ENTRY_LIMIT, acquire_store_lock, ensure_gitignore};

impl OutcomeCache {
    pub fn insert_with_bytes(&mut self, path: &str, bytes: &[u8], outcome: Outcome) -> bool {
        self.insert_digest(path, blake3::hash(bytes).into(), outcome)
    }

    pub(crate) fn insert_digest(&mut self, path: &str, digest: [u8; 32], outcome: Outcome) -> bool {
        if !is_valid_key(path) {
            return false;
        }
        let Some(signature) = with_discovered_file_stats(|cached_stats| {
            file_stat_signature(Path::new(path), &self.base_directory, cached_stats)
        }) else {
            return false;
        };
        let key = self.key(path.to_string(), signature, digest);
        key.is_some_and(|key| self.record(key, outcome))
    }

    pub fn insert_with_signature(
        &mut self,
        path: &str,
        bytes: &[u8],
        signature: StatSignature,
        outcome: Outcome,
    ) -> bool {
        if !is_valid_key(path) {
            return false;
        }
        let key = self.key(path.to_string(), signature, blake3::hash(bytes).into());
        key.is_some_and(|key| self.record(key, outcome))
    }

    pub fn insert(&mut self, path: &str, outcome: Outcome) -> bool {
        if !is_valid_key(path) {
            return false;
        }
        let Some(key) = self.file_key(path) else {
            return false;
        };
        self.record(key, outcome)
    }

    pub fn save(&mut self) -> bool {
        if !self.dirty {
            return true;
        }
        if fs::create_dir_all(&self.cache_directory).is_err() || ensure_gitignore(&self.cache_directory).is_err() {
            return false;
        }
        let Some(_lock) = acquire_store_lock(&self.store_path) else {
            return false;
        };
        if !self.dirty_keys.is_empty() {
            self.merge_on_disk();
        }
        self.prune_deleted();
        let written = super::compact::write_entries(
            &self.store_path,
            &self.entries,
            &self.facts,
            &self.toolchain_fingerprint,
        );
        if written.is_ok() {
            self.dirty = false;
            self.dirty_keys.clear();
        }
        written.is_ok()
    }

    pub(super) fn file_key(&self, path: &str) -> Option<CacheKey> {
        let mut file = fs::File::open(self.resolve_path(path)).ok()?;
        let before = file.metadata().ok()?;
        if !before.is_file() {
            return None;
        }
        let content_hash = hash_file(&mut file)?;
        let after = file.metadata().ok()?;
        let signature = StatSignature::from_metadata(&before);
        if signature != StatSignature::from_metadata(&after) {
            return None;
        }
        self.key(path.to_string(), signature, content_hash)
    }

    pub(super) fn contract_hash(&self, path: &str) -> Option<[u8; 32]> {
        let contract = crate::contract::load_contract(Some(&self.resolve_path(path))).ok()?;
        Some(blake3::hash(&bincode::serialize(&contract).ok()?).into())
    }

    fn key(&self, path: String, signature: StatSignature, content_hash: [u8; 32]) -> Option<CacheKey> {
        Some(CacheKey {
            contract_hash: self.contract_hash(&path)?,
            path,
            signature,
            content_hash,
            toolchain_fingerprint: self.toolchain_fingerprint.clone(),
        })
    }

    fn record(&mut self, key: CacheKey, outcome: Outcome) -> bool {
        if matches!(&outcome, Outcome::Unchecked(_)) {
            return false;
        }
        let (light, facts) = split(outcome);
        self.store(CacheEntry { key, light }, facts);
        true
    }

    fn store(&mut self, entry: CacheEntry, facts: Option<CheckedFacts>) {
        let path = entry.key.path.clone();
        self.evict_one(&path);
        record_facts(&mut self.facts, &path, facts);
        self.entries.insert(path.clone(), entry);
        self.dirty_keys.insert(path);
        self.dirty = true;
    }

    fn evict_one(&mut self, path: &str) {
        if self.entries.len() >= ENTRY_LIMIT
            && !self.entries.contains_key(path)
            && let Some(evicted) = self.entries.keys().next().cloned()
        {
            self.entries.remove(&evicted);
            self.facts.remove(&evicted);
        }
    }

    fn merge_on_disk(&mut self) {
        let Some((mut disk_entries, mut disk_facts)) =
            super::compact::read_entries(&self.store_path, &self.toolchain_fingerprint)
        else {
            return;
        };
        for path in &self.dirty_keys {
            if let Some(entry) = self.entries.remove(path) {
                record_facts(&mut disk_facts, path, self.facts.remove(path));
                disk_entries.insert(path.clone(), entry);
            } else {
                disk_entries.remove(path);
                disk_facts.remove(path);
            }
        }
        trim_to_limit(&mut disk_entries, &mut disk_facts, &self.dirty_keys);
        self.entries = disk_entries;
        self.facts = disk_facts;
    }

    fn prune_deleted(&mut self) {
        let base = &self.base_directory;
        self.entries.retain(|path, _| resolve_path(base, path).is_file());
        self.facts.retain(|path, _| self.entries.contains_key(path));
    }
}

fn trim_to_limit(entries: &mut FxHashMap<String, CacheEntry>, facts: &mut FactsMap, protected: &FxHashSet<String>) {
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
    }
}

fn record_facts(recorded: &mut FactsMap, path: &str, facts: Option<CheckedFacts>) {
    match facts {
        Some(facts) => {
            recorded.insert(path.to_string(), facts);
        }
        None => {
            recorded.remove(path);
        }
    }
}
