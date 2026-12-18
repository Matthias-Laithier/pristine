use std::path::Path;

use rayon::prelude::*;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

use crate::files::paths::{FileStat, with_discovered_file_stats};
use crate::reports::outcomes::{CheckedOutcome, Outcome};

use super::OutcomeCache;
use super::PARALLEL_MINIMUM;
use super::entries::{CacheEntry, FactsMap, LightOutcome};
use super::stats::Located;
use super::store::{ENTRY_LIMIT, FACTS_STORE_NAME, STORE_VERSION, read_store};

impl OutcomeCache {
    pub fn lookup(&self, relative_path: &str) -> Option<Outcome> {
        let located = self.locate(relative_path)?;
        let key = self.file_key(&located)?;
        let entry = self
            .entries
            .get(located.key.as_ref())
            .filter(|entry| entry.key == key)?;
        Some(self.restored(located.key.as_ref(), &entry.light))
    }

    pub fn lookup_fast(&self, relative_path: &str) -> Option<Outcome> {
        with_discovered_file_stats(|cached_stats| self.lookup_fast_with_stats(relative_path, cached_stats))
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
            partition_hits(paths, resolved, |hit| self.restored(hit.0.key.as_ref(), hit.1))
        })
    }

    pub fn hydrate_facts(&mut self, outcomes: &mut FxHashMap<String, Outcome>) {
        let facts = self.take_facts();
        for (path, outcome) in outcomes.iter_mut() {
            self.hydrate_one(&facts, path, outcome);
        }
        self.replace_facts(facts);
    }

    fn hydrate_one(&self, facts: &FactsMap, path: &str, outcome: &mut Outcome) {
        let Some(located) = self.locate(path) else {
            return;
        };
        let Some(record) = facts.get(located.key.as_ref()) else {
            return;
        };
        let Outcome::Checked(checked) = outcome else {
            return;
        };
        if carries_no_facts(checked) {
            record.apply(checked);
        }
    }

    fn lookup_fast_with_stats(
        &self,
        relative_path: &str,
        cached_stats: Option<&FxHashMap<String, FileStat>>,
    ) -> Option<Outcome> {
        let located = self.locate(relative_path)?;
        let entry = self.verified_entry(&located, cached_stats)?;
        Some(self.restored(located.key.as_ref(), &entry.light))
    }

    fn verified_entry<'a>(
        &'a self,
        located: &Located<'_>,
        cached_stats: Option<&FxHashMap<String, FileStat>>,
    ) -> Option<&'a CacheEntry> {
        let entry = self.entries.get(located.key.as_ref())?;
        if entry.key.toolchain_fingerprint != self.toolchain_fingerprint {
            return None;
        }
        let signature = located.signature(cached_stats)?;
        (entry.key.signature == signature && entry.key.contract_hash == self.contract_hash(&entry.key.path)?)
            .then_some(entry)
    }

    fn restored(&self, relative_path: &str, light: &LightOutcome) -> Outcome {
        let facts = match light {
            LightOutcome::Checked(_) => self.facts().get(relative_path),
            _ => None,
        };
        light.restore(facts)
    }

    fn resolve<'a>(
        &'a self,
        path: &'a str,
        cached_stats: Option<&FxHashMap<String, FileStat>>,
    ) -> Option<(Located<'a>, &'a LightOutcome)> {
        let located = self.locate(path)?;
        let entry = self.verified_entry(&located, cached_stats)?;
        Some((located, &entry.light))
    }

    fn resolve_all<'a>(
        &'a self,
        paths: &'a [String],
        cached_stats: Option<&FxHashMap<String, FileStat>>,
    ) -> Vec<Option<(Located<'a>, &'a LightOutcome)>> {
        if paths.len() >= PARALLEL_MINIMUM {
            paths.par_iter().map(|path| self.resolve(path, cached_stats)).collect()
        } else {
            paths.iter().map(|path| self.resolve(path, cached_stats)).collect()
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct FactsStore {
    pub(super) version: u32,
    pub(super) toolchain_fingerprint: String,
    pub(super) entries: FactsMap,
}

pub(super) fn read_facts(
    cache_directory: &Path,
    toolchain_fingerprint: &str,
    entries: &FxHashMap<String, CacheEntry>,
) -> FactsMap {
    let store: Option<FactsStore> = read_store(&cache_directory.join(FACTS_STORE_NAME));
    let mut facts = store
        .filter(|store| {
            store.version == STORE_VERSION
                && store.toolchain_fingerprint == toolchain_fingerprint
                && store.entries.len() <= ENTRY_LIMIT
        })
        .map(|store| store.entries)
        .unwrap_or_default();
    facts.retain(|path, _| entries.contains_key(path));
    facts
}

fn carries_no_facts(checked: &CheckedOutcome) -> bool {
    checked.clone_blocks.is_empty()
        && checked.py_imports.is_empty()
        && checked.rust_imports.is_empty()
        && checked.script_specs.is_empty()
        && checked.py_blocks.is_empty()
        && checked.structural_blocks.is_empty()
        && checked.singleton_facts.is_none()
        && checked.cohesion_facts.is_none()
        && checked.contract_hits.is_none()
        && checked.type_records.is_none()
        && checked.source_signature.is_none()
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
