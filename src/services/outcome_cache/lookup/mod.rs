mod contracts;
mod materialize;

use std::path::Path;

use rayon::prelude::*;
use rustc_hash::FxHashMap;

use crate::files::paths::{FileStat, with_discovered_file_stats};
use crate::reports::outcomes::Outcome;

use super::OutcomeCache;
use super::entries::{CacheEntry, LightOutcome, StatSignature};
use super::hashing::matches_content_hash;
use super::stats::{file_stat_lookup, is_valid_key, stat_location};
use super::store::{PARALLEL_MINIMUM, RACY_WINDOW_NS, current_time_ns};

pub(super) use self::contracts::DirContractHashes;

impl OutcomeCache {
    pub fn lookup(&self, path: &str) -> Option<Outcome> {
        if !is_valid_key(path) {
            return None;
        }
        let key = self.file_key(path)?;
        let entry = self.entries.get(path).filter(|entry| entry.key == key)?;
        if !self.has_valid_facts(path, &entry.light) {
            return None;
        }
        Some(self.restored(path, &entry.light))
    }

    pub fn lookup_fast(&self, path: &str) -> Option<Outcome> {
        let lookup_now_ns = current_time_ns();
        with_discovered_file_stats(|cached_stats| {
            let entry = self.verified_entry(path, cached_stats, None, lookup_now_ns)?;
            Some(self.restored(path, &entry.light))
        })
    }

    pub fn lookup_fast_light_batch(&self, paths: &[String]) -> (FxHashMap<String, Outcome>, Vec<String>) {
        with_discovered_file_stats(|cached_stats| self.lookup_batch(paths, cached_stats, false))
    }

    pub fn lookup_fast_batch(&self, paths: &[String]) -> (FxHashMap<String, Outcome>, Vec<String>) {
        with_discovered_file_stats(|cached_stats| self.lookup_batch(paths, cached_stats, true))
    }

    pub(crate) fn take_fast_batch(
        &mut self,
        paths: &[String],
        with_facts: bool,
        keep_if_misses: bool,
    ) -> (FxHashMap<String, Outcome>, Vec<String>) {
        if paths.is_empty() {
            return (FxHashMap::default(), Vec::new());
        }
        if self.entries.is_empty() {
            return (FxHashMap::default(), paths.to_vec());
        }
        let verified = with_discovered_file_stats(|cached_stats| self.verify_batch(paths, cached_stats));
        let any_miss = verified.iter().any(|&ok| !ok);
        let preserve_entries_for_compaction = keep_if_misses && any_miss;
        if preserve_entries_for_compaction {
            return self.clone_verified(paths, &verified, with_facts);
        }
        self.take_verified(paths, &verified, with_facts)
    }

    fn lookup_batch(
        &self,
        paths: &[String],
        cached_stats: Option<&FxHashMap<String, FileStat>>,
        with_facts: bool,
    ) -> (FxHashMap<String, Outcome>, Vec<String>) {
        if self.entries.is_empty() {
            return (FxHashMap::default(), paths.to_vec());
        }
        let verified = self.verify_batch(paths, cached_stats);
        self.clone_verified(paths, &verified, with_facts)
    }

    fn verify_batch(&self, paths: &[String], cached_stats: Option<&FxHashMap<String, FileStat>>) -> Vec<bool> {
        let dir_contracts = self.batch_contract_hashes(paths);
        let lookup_now_ns = current_time_ns();
        if paths.len() >= PARALLEL_MINIMUM {
            paths
                .par_iter()
                .map(|path| {
                    self.verified_entry(path, cached_stats, Some(&dir_contracts), lookup_now_ns)
                        .is_some()
                })
                .collect()
        } else {
            paths
                .iter()
                .map(|path| {
                    self.verified_entry(path, cached_stats, Some(&dir_contracts), lookup_now_ns)
                        .is_some()
                })
                .collect()
        }
    }

    fn has_valid_facts(&self, key: &str, light: &LightOutcome) -> bool {
        !matches!(light, LightOutcome::Checked(_)) || self.facts.contains_key(key)
    }

    fn verified_entry<'a>(
        &'a self,
        path: &str,
        cached_stats: Option<&FxHashMap<String, FileStat>>,
        dir_contracts: Option<&DirContractHashes<'_>>,
        lookup_now_ns: i64,
    ) -> Option<&'a CacheEntry> {
        if !is_valid_key(path) {
            return None;
        }
        let entry = self.entries.get(path)?;
        if !self.has_valid_facts(path, &entry.light) {
            return None;
        }
        let parsed = Path::new(path);
        let location = stat_location(parsed, &self.base_directory);
        let stat = file_stat_lookup(parsed, location.as_ref(), cached_stats)?;
        let signature = stat.signature();
        if entry.key.signature != signature {
            return None;
        }
        if entry.key.contract_hash != self.resolve_contract_hash(path, &stat, dir_contracts)? {
            return None;
        }
        if is_stat_clean(signature, entry.recorded_ns, lookup_now_ns) {
            return Some(entry);
        }
        let allow_head = matches!(&entry.light, LightOutcome::Skipped(_) | LightOutcome::Unsupported(_));
        matches_content_hash(location.as_ref(), &entry.key.content_hash, signature.size, allow_head).then_some(entry)
    }

    pub(super) fn restored(&self, path: &str, light: &LightOutcome) -> Outcome {
        let facts = match light {
            LightOutcome::Checked(_) => self.facts.get(path),
            _ => None,
        };
        light.restore(facts)
    }
}

fn is_stat_clean(signature: StatSignature, recorded_ns: i64, lookup_now_ns: i64) -> bool {
    if !cfg!(unix) || recorded_ns <= RACY_WINDOW_NS || lookup_now_ns <= RACY_WINDOW_NS {
        return false;
    }
    let safe_before = i128::from(recorded_ns.min(lookup_now_ns) - RACY_WINDOW_NS);
    signature.mtime_ns <= safe_before && signature.ctime_ns <= safe_before
}
