use std::path::Path;

use rayon::prelude::*;
use rustc_hash::FxHashMap;

use crate::files::paths::{FileStat, with_discovered_file_stats};
use crate::reports::outcomes::Outcome;

use super::OutcomeCache;
use super::PARALLEL_MINIMUM;
use super::entries::{CacheEntry, LightOutcome};
use super::stats::{file_stat_signature, is_valid_key, matches_content_hash};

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
        with_discovered_file_stats(|cached_stats| {
            let entry = self.verified_entry(path, cached_stats)?;
            Some(self.restored(path, &entry.light))
        })
    }

    pub fn lookup_fast_light_batch(&self, paths: &[String]) -> (FxHashMap<String, Outcome>, Vec<String>) {
        with_discovered_file_stats(|cached_stats| {
            let resolved = self.resolve_all(paths, cached_stats);
            partition_hits(paths, resolved, |hit| hit.1.restore(None))
        })
    }

    pub fn lookup_fast_batch(&self, paths: &[String]) -> (FxHashMap<String, Outcome>, Vec<String>) {
        with_discovered_file_stats(|cached_stats| {
            let resolved = self.resolve_all(paths, cached_stats);
            partition_hits(paths, resolved, |hit| self.restored(hit.0, hit.1))
        })
    }

    fn has_valid_facts(&self, key: &str, light: &LightOutcome) -> bool {
        !matches!(light, LightOutcome::Checked(_)) || self.facts.contains_key(key)
    }

    fn verified_entry<'a>(
        &'a self,
        path: &str,
        cached_stats: Option<&FxHashMap<String, FileStat>>,
    ) -> Option<&'a CacheEntry> {
        if !is_valid_key(path) {
            return None;
        }
        let entry = self.entries.get(path)?;
        if entry.key.toolchain_fingerprint != self.toolchain_fingerprint || !self.has_valid_facts(path, &entry.light) {
            return None;
        }
        let signature = file_stat_signature(Path::new(path), &self.base_directory, cached_stats)?;
        if entry.key.signature != signature || entry.key.contract_hash != self.contract_hash(path)? {
            return None;
        }
        let allow_head = matches!(&entry.light, LightOutcome::Skipped(_) | LightOutcome::Unsupported(_));
        let location = self.resolve_path(path);
        matches_content_hash(&location, &entry.key.content_hash, allow_head).then_some(entry)
    }

    fn restored(&self, path: &str, light: &LightOutcome) -> Outcome {
        let facts = match light {
            LightOutcome::Checked(_) => self.facts.get(path),
            _ => None,
        };
        light.restore(facts)
    }

    fn resolve<'a>(
        &'a self,
        path: &'a str,
        cached_stats: Option<&FxHashMap<String, FileStat>>,
    ) -> Option<(&'a str, &'a LightOutcome)> {
        let entry = self.verified_entry(path, cached_stats)?;
        Some((path, &entry.light))
    }

    fn resolve_all<'a>(
        &'a self,
        paths: &'a [String],
        cached_stats: Option<&FxHashMap<String, FileStat>>,
    ) -> Vec<Option<(&'a str, &'a LightOutcome)>> {
        if paths.len() >= PARALLEL_MINIMUM {
            paths.par_iter().map(|path| self.resolve(path, cached_stats)).collect()
        } else {
            paths.iter().map(|path| self.resolve(path, cached_stats)).collect()
        }
    }
}

fn partition_hits<T>(
    paths: &[String],
    resolved: Vec<Option<T>>,
    mut to_outcome: impl FnMut(&T) -> Outcome,
) -> (FxHashMap<String, Outcome>, Vec<String>) {
    let mut hits = FxHashMap::default();
    let mut misses = Vec::new();
    for (path, resolved) in paths.iter().zip(resolved) {
        match resolved {
            Some(hit) => {
                hits.insert(path.clone(), to_outcome(&hit));
            }
            None => misses.push(path.clone()),
        }
    }
    (hits, misses)
}
