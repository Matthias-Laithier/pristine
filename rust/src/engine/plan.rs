use std::cmp::Reverse;
use std::fs;

use rayon::prelude::*;
use rustc_hash::FxHashMap;

use crate::catalog::check_listing::matches_selector;
use crate::checks::definitions::PathCheck;
use crate::checks::registry::path_checks;
use crate::files::paths::{FileStat, discovered_file_stat, discovered_file_stats};
use crate::imports::repository::graph::build_import_graph_arc;
use crate::reports::triage::DependencyEdge;

pub const GRAPH_CONTEXT_CHECKS: &[&str] = &["TEST-9", "DEP-3", "DEP-6", "DEP-7", "DEP-8", "DEP-12", "DEP-14"];

const IMPORT_FACT_CHECKS: &[&str] = &[
    "STR-12", "STR-15", "STR-19", "DEP-3", "DEP-6", "DEP-7", "DEP-8", "DEP-9", "DEP-10", "DEP-12", "DEP-13", "DEP-14",
    "DEP-15", "TEST-9",
];
const LPT_MINIMUM: usize = 16;
const PARALLEL_LPT_MINIMUM: usize = 256;

#[derive(Clone, Copy)]
pub(super) struct FactNeeds {
    pub(super) imports: bool,
    pub(super) clones: bool,
    pub(super) structural: bool,
    pub(super) cohesion: bool,
    pub(super) contracts: bool,
    pub(super) types: bool,
    pub(super) singletons: bool,
}

impl FactNeeds {
    pub(super) fn all() -> Self {
        Self {
            imports: true,
            clones: true,
            structural: true,
            cohesion: true,
            contracts: true,
            types: true,
            singletons: true,
        }
    }

    pub(super) fn for_selectors(only: &[String], need_edges: bool) -> Self {
        if only.is_empty() {
            return Self::all();
        }
        Self {
            imports: need_edges || any_selected(IMPORT_FACT_CHECKS, only),
            clones: any_selected(&["STR-10"], only),
            structural: any_selected(&["STR-22"], only),
            cohesion: any_selected(&["STR-19"], only),
            contracts: any_selected(&["DEP-13"], only),
            types: any_selected(&["STR-23"], only),
            singletons: any_selected(&["DEP-10"], only),
        }
    }
}

pub fn default_jobs() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1)
}

pub(super) fn is_selected(check_id: &str, only: &[String]) -> bool {
    only.is_empty() || only.iter().any(|selector| matches_selector(check_id, selector))
}

fn any_selected(ids: &[&str], only: &[String]) -> bool {
    ids.iter().any(|id| is_selected(id, only))
}

pub(super) fn selected_path_checks(only: &[String]) -> Vec<&'static PathCheck> {
    path_checks()
        .iter()
        .copied()
        .filter(|check| is_selected(check.check_id, only))
        .collect()
}

pub(super) fn run_in_pool<R: Send>(pool: &Option<rayon::ThreadPool>, op: impl FnOnce() -> R + Send) -> R {
    match pool {
        Some(pool) => pool.install(op),
        None => op(),
    }
}

fn file_size(path: &str, cached: Option<&FxHashMap<String, FileStat>>) -> u64 {
    if let Some(size) = cached.and_then(|stats| stats.get(path)).map(|stat| stat.size) {
        return size;
    }
    if let Some(size) = discovered_file_stat(path).map(|stat| stat.size) {
        return size;
    }
    fs::metadata(path).map(|metadata| metadata.len()).unwrap_or(0)
}

fn sequential_sizes(owned: Vec<String>, cached: Option<&FxHashMap<String, FileStat>>) -> Vec<(u64, String)> {
    owned
        .into_iter()
        .map(|path| {
            let size = file_size(&path, cached);
            (size, path)
        })
        .collect()
}

fn parallel_sizes(
    owned: Vec<String>,
    cached: Option<&FxHashMap<String, FileStat>>,
    pool: &Option<rayon::ThreadPool>,
) -> Vec<(u64, String)> {
    run_in_pool(pool, || {
        owned
            .into_par_iter()
            .map(|path| {
                let size = file_size(&path, cached);
                (size, path)
            })
            .collect()
    })
}

pub(super) fn sort_lpt(paths: &mut Vec<String>, pool: &Option<rayon::ThreadPool>) {
    if paths.len() < LPT_MINIMUM {
        return;
    }
    let cached = discovered_file_stats();
    let owned = std::mem::take(paths);
    let mut sized = if owned.len() >= PARALLEL_LPT_MINIMUM {
        parallel_sizes(owned, cached.as_ref(), pool)
    } else {
        sequential_sizes(owned, cached.as_ref())
    };
    sized.sort_unstable_by_key(|(size, _)| Reverse(*size));
    *paths = sized.into_iter().map(|(_, path)| path).collect();
}

pub(super) fn import_edges(
    files: &[String],
    graph_files: Option<&[String]>,
    need_edges: bool,
) -> Option<Vec<DependencyEdge>> {
    if !need_edges {
        return None;
    }
    let graph = build_import_graph_arc(graph_files.unwrap_or(files));
    Some(
        graph
            .edges
            .iter()
            .map(|edge| DependencyEdge {
                source: edge.source.clone(),
                target: edge.target.clone(),
            })
            .collect(),
    )
}
