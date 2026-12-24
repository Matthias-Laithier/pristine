use rayon::prelude::*;
use rustc_hash::FxHashSet;

use crate::imports::barrels::is_pure_barrel_source;
use crate::imports::repository::session::ImportGraph;

use super::cycles::Directories;

const PARALLEL_BARREL_THRESHOLD: usize = 8;

fn is_barrel_candidate(path: &str, directories: &Directories, barrels: &FxHashSet<String>) -> bool {
    path.ends_with("__init__.py") && directories.contains_key(path) && !barrels.contains(path)
}

fn collect_barrel_candidates<'a>(
    repository: &'a ImportGraph,
    directories: &Directories,
    barrels: &FxHashSet<String>,
) -> Vec<&'a str> {
    let mut seen: FxHashSet<&str> = FxHashSet::default();
    repository
        .edges
        .iter()
        .flat_map(|edge| [edge.source.as_str(), edge.target.as_str()])
        .filter(|path| is_barrel_candidate(path, directories, barrels) && seen.insert(*path))
        .collect()
}

pub(super) fn extend_barrels(repository: &ImportGraph, directories: &Directories, barrels: &mut FxHashSet<String>) {
    let candidates = collect_barrel_candidates(repository, directories, barrels);
    let is_barrel = |path: &&str| repository.sources.get(*path).is_some_and(is_pure_barrel_source);
    let found: Vec<String> = if candidates.len() >= PARALLEL_BARREL_THRESHOLD {
        candidates
            .par_iter()
            .copied()
            .filter(is_barrel)
            .map(str::to_string)
            .collect()
    } else {
        candidates
            .iter()
            .copied()
            .filter(is_barrel)
            .map(str::to_string)
            .collect()
    };
    barrels.extend(found);
}
