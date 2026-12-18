mod facts;
mod inspect;
mod plan;
mod workers;

use std::path::Path;

use rustc_hash::FxHashMap;

use crate::checks::definitions::PathCheck;
use crate::files::git::repository_root;
use crate::reports::findings::Finding;
use crate::reports::outcomes::Outcome;
use crate::services::outcome_cache::OutcomeCache;

pub use self::inspect::inspect_file;
use self::plan::{FactNeeds, import_edges, selected_path_checks, sort_lpt};
pub use self::plan::{GRAPH_CONTEXT_CHECKS, default_jobs};
use self::workers::{Fresh, PathRun};

pub struct ExecutionResult {
    pub outcomes: FxHashMap<String, Outcome>,
    pub path_findings: Vec<Finding>,
    pub edges: Option<Vec<crate::reports::triage::DependencyEdge>>,
}

struct Execution<'a> {
    files: &'a [String],
    only: &'a [String],
    need_edges: bool,
    graph_files: Option<&'a [String]>,
    jobs: usize,
    pool: Option<rayon::ThreadPool>,
    cache: Option<OutcomeCache>,
    outcomes: FxHashMap<String, Outcome>,
}

type Lookup = (FxHashMap<String, Outcome>, Vec<String>);

fn open_cache(no_cache: bool) -> Option<OutcomeCache> {
    if no_cache {
        return None;
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| Path::new(".").to_path_buf());
    let cache_root = repository_root(&cwd).unwrap_or_else(|| cwd.clone());
    Some(OutcomeCache::open(&cache_root))
}

fn lookup(cache: &Option<OutcomeCache>, files: &[String]) -> Lookup {
    match cache.as_ref() {
        Some(store) => store.lookup_fast_light_batch(files),
        None => (FxHashMap::default(), files.to_vec()),
    }
}

fn store_outcome(store: &mut OutcomeCache, path: &str, bytes: Option<Vec<u8>>, outcome: &Outcome) {
    if let Some(raw) = bytes {
        store.insert_with_bytes(path, &raw, outcome.clone());
    } else {
        store.insert(path, outcome.clone());
    }
}

impl Execution<'_> {
    fn inspect_pending(&mut self, mut unchecked: Vec<String>) {
        if unchecked.is_empty() {
            return;
        }
        sort_lpt(&mut unchecked, &self.pool);
        let keep_bytes = self.cache.is_some();
        let only: &[String] = if keep_bytes { &[] } else { self.only };
        let needs = if keep_bytes {
            FactNeeds::all()
        } else {
            FactNeeds::for_selectors(self.only, self.need_edges)
        };
        let fresh = workers::inspect_files(&unchecked, self.jobs, &self.pool, keep_bytes, only, needs);
        self.store_fresh(fresh);
    }

    fn store_fresh(&mut self, fresh: Vec<Fresh>) {
        for (path, outcome, bytes) in fresh {
            if let Some(store) = self.cache.as_mut() {
                store_outcome(store, &path, bytes, &outcome);
            }
            self.outcomes.insert(path, outcome);
        }
        if let Some(store) = self.cache.as_mut() {
            let _ = store.save();
        }
    }

    fn snapshot_key(&self, selected: &[&PathCheck]) -> Option<[u8; 32]> {
        let can_cache = self.cache.is_some() && self.graph_files.is_none() && !selected.is_empty();
        if !can_cache {
            return None;
        }
        self.cache
            .as_ref()
            .map(|store| store.path_snapshot_key(self.files, self.only))
    }

    fn cached_paths(&self, snapshot: Option<[u8; 32]>) -> Option<Vec<Finding>> {
        if self.need_edges {
            return None;
        }
        let store = self.cache.as_ref()?;
        let key = snapshot?;
        store.path_findings_lookup(&key)
    }

    fn hydrate(&mut self) {
        if let Some(store) = self.cache.as_mut() {
            store.hydrate_facts(&mut self.outcomes);
        }
    }

    fn save_paths(&self, snapshot: Option<[u8; 32]>, findings: &[Finding]) {
        let (Some(store), Some(key)) = (self.cache.as_ref(), snapshot) else {
            return;
        };
        let _ = store.path_findings_save(key, findings.to_vec());
    }

    fn result(
        self,
        path_findings: Vec<Finding>,
        edges: Option<Vec<crate::reports::triage::DependencyEdge>>,
    ) -> ExecutionResult {
        ExecutionResult {
            outcomes: self.outcomes,
            path_findings,
            edges,
        }
    }

    fn finish(mut self) -> ExecutionResult {
        let selected = selected_path_checks(self.only);
        if selected.is_empty() && !self.need_edges {
            return self.result(Vec::new(), None);
        }
        let snapshot = self.snapshot_key(&selected);
        if let Some(findings) = self.cached_paths(snapshot) {
            return self.result(findings, None);
        }
        self.hydrate();
        let _graph_session = workers::seed_graph(&self.outcomes);
        let mut findings = workers::run_path_checks(PathRun {
            checks: &selected,
            files: self.files,
            graph_files: self.graph_files,
            outcomes: &self.outcomes,
            pool: &self.pool,
            jobs: self.jobs,
        });
        workers::filter_graph_findings(self.files, self.graph_files, &mut findings);
        self.save_paths(snapshot, &findings);
        let edges = import_edges(self.files, self.graph_files, self.need_edges);
        self.result(findings, edges)
    }
}

pub fn execute_checks(
    files: &[String],
    jobs: usize,
    no_cache: bool,
    only: &[String],
    need_edges: bool,
    graph_files: Option<&[String]>,
) -> ExecutionResult {
    let cache = open_cache(no_cache);
    let (outcomes, unchecked) = lookup(&cache, files);
    let jobs = jobs.max(1);
    let mut execution = Execution {
        files,
        only,
        need_edges,
        graph_files,
        jobs,
        pool: workers::custom_pool(jobs),
        cache,
        outcomes,
    };
    execution.inspect_pending(unchecked);
    execution.finish()
}
