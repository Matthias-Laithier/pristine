use std::fs;
use std::path::Path;

use rayon::prelude::*;
use rustc_hash::FxHashMap;

use crate::files::paths::{FileStat, with_discovered_file_stats};
use crate::reports::outcomes::Outcome;

use super::OutcomeCache;
use super::entries::{CacheEntry, CacheKey, CheckedFacts, StatSignature, record_facts, split, split_ref};
use super::hashing::hash_file;
use super::lookup::DirContractHashes;
use super::stats::{file_stat_lookup, file_stat_signature, find_deleted_paths, is_valid_key, stat_location};
use super::store::{ENTRY_LIMIT, PARALLEL_MINIMUM, current_time_ns};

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
        key.is_some_and(|key| self.record(key, outcome, current_time_ns()))
    }

    pub(crate) fn insert_digests_batch(&mut self, items: &[(&str, [u8; 32], &Outcome)], recorded_ns: i64) {
        let valid: Vec<(&str, [u8; 32], &Outcome)> = items
            .iter()
            .copied()
            .filter(|(path, _, outcome)| is_valid_key(path) && !matches!(outcome, Outcome::Unchecked(_)))
            .collect();
        if valid.is_empty() {
            return;
        }
        let dir_contracts = self.batch_contract_hashes_for(valid.iter().map(|(path, _, _)| *path));
        let keys =
            with_discovered_file_stats(|cached_stats| self.resolve_batch_keys(&valid, cached_stats, &dir_contracts));
        self.entries.reserve(valid.len());
        self.facts.reserve(valid.len());
        self.dirty_keys.reserve(valid.len());
        for (key, (_, _, outcome)) in keys.into_iter().zip(valid) {
            if let Some(key) = key {
                self.record_ref(key, outcome, recorded_ns);
            }
        }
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
        key.is_some_and(|key| self.record(key, outcome, current_time_ns()))
    }

    pub fn insert(&mut self, path: &str, outcome: Outcome) -> bool {
        if !is_valid_key(path) {
            return false;
        }
        let recorded_ns = current_time_ns();
        let Some(key) = self.file_key(path) else {
            return false;
        };
        self.record(key, outcome, recorded_ns)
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

    fn resolve_batch_keys(
        &self,
        items: &[(&str, [u8; 32], &Outcome)],
        cached_stats: Option<&FxHashMap<String, FileStat>>,
        dir_contracts: &DirContractHashes<'_>,
    ) -> Vec<Option<CacheKey>> {
        if items.len() >= PARALLEL_MINIMUM {
            items
                .par_iter()
                .map(|(path, digest, _)| self.resolve_batch_key(path, *digest, cached_stats, dir_contracts))
                .collect()
        } else {
            items
                .iter()
                .map(|(path, digest, _)| self.resolve_batch_key(path, *digest, cached_stats, dir_contracts))
                .collect()
        }
    }

    fn resolve_batch_key(
        &self,
        path: &str,
        content_hash: [u8; 32],
        cached_stats: Option<&FxHashMap<String, FileStat>>,
        dir_contracts: &DirContractHashes<'_>,
    ) -> Option<CacheKey> {
        let parsed = Path::new(path);
        let location = stat_location(parsed, &self.base_directory);
        let stat = file_stat_lookup(parsed, location.as_ref(), cached_stats)?;
        let contract_hash = self.resolve_contract_hash(path, &stat, Some(dir_contracts))?;
        Some(CacheKey {
            path: path.to_string(),
            contract_hash,
            signature: stat.signature(),
            content_hash,
        })
    }

    fn key(&self, path: String, signature: StatSignature, content_hash: [u8; 32]) -> Option<CacheKey> {
        Some(CacheKey {
            contract_hash: self.contract_hash(&path)?,
            path,
            signature,
            content_hash,
        })
    }

    fn record(&mut self, key: CacheKey, outcome: Outcome, recorded_ns: i64) -> bool {
        if matches!(&outcome, Outcome::Unchecked(_)) {
            return false;
        }
        let (light, facts) = split(outcome);
        self.store(
            CacheEntry {
                key,
                light,
                recorded_ns,
            },
            facts,
        );
        true
    }

    fn record_ref(&mut self, key: CacheKey, outcome: &Outcome, recorded_ns: i64) {
        let (light, facts) = split_ref(outcome);
        self.store(
            CacheEntry {
                key,
                light,
                recorded_ns,
            },
            facts,
        );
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
            self.dirty_keys.insert(evicted);
        }
    }

    pub(super) fn prune_deleted(&mut self) {
        for path in find_deleted_paths(&self.base_directory, self.entries.keys()) {
            self.entries.remove(&path);
            self.facts.remove(&path);
            self.dirty_keys.insert(path);
        }
    }
}
