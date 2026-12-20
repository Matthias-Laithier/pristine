use rayon::prelude::*;
use rustc_hash::FxHashMap;

use crate::reports::outcomes::Outcome;

use super::super::OutcomeCache;
use super::super::store::PARALLEL_MINIMUM;

impl OutcomeCache {
    pub(super) fn clone_verified(
        &self,
        paths: &[String],
        verified: &[bool],
        with_facts: bool,
    ) -> (FxHashMap<String, Outcome>, Vec<String>) {
        let (hit_paths, misses) = partition_verified(paths, verified);
        if hit_paths.len() >= PARALLEL_MINIMUM {
            let restored: Vec<(String, Outcome)> = hit_paths
                .par_iter()
                .filter_map(|&path| self.clone_entry(path, with_facts))
                .collect();
            let mut hits = FxHashMap::with_capacity_and_hasher(restored.len(), Default::default());
            hits.extend(restored);
            return (hits, misses);
        }
        let mut hits = FxHashMap::with_capacity_and_hasher(hit_paths.len(), Default::default());
        for path in hit_paths {
            if let Some((key, outcome)) = self.clone_entry(path, with_facts) {
                hits.insert(key, outcome);
            }
        }
        (hits, misses)
    }

    pub(super) fn take_verified(
        &mut self,
        paths: &[String],
        verified: &[bool],
        with_facts: bool,
    ) -> (FxHashMap<String, Outcome>, Vec<String>) {
        let mut hits = FxHashMap::with_capacity_and_hasher(paths.len(), Default::default());
        let mut misses = Vec::new();
        for (path, &ok) in paths.iter().zip(verified) {
            if !ok {
                misses.push(path.clone());
                continue;
            }
            let Some(entry) = self.entries.remove(path) else {
                continue;
            };
            let facts = if with_facts { self.facts.remove(path) } else { None };
            hits.insert(entry.key.path, entry.light.into_outcome(facts));
        }
        (hits, misses)
    }

    fn clone_entry(&self, path: &str, with_facts: bool) -> Option<(String, Outcome)> {
        let entry = self.entries.get(path)?;
        let outcome = if with_facts {
            self.restored(path, &entry.light)
        } else {
            entry.light.restore(None)
        };
        Some((path.to_string(), outcome))
    }
}

fn partition_verified<'a>(paths: &'a [String], verified: &[bool]) -> (Vec<&'a str>, Vec<String>) {
    let mut hits = Vec::with_capacity(paths.len());
    let mut misses = Vec::new();
    for (path, &ok) in paths.iter().zip(verified) {
        if ok {
            hits.push(path.as_str());
        } else {
            misses.push(path.clone());
        }
    }
    (hits, misses)
}
