mod facts;
mod inspect;
mod plan;
mod process;
mod workers;

use std::path::Path;

use rustc_hash::FxHashMap;

use crate::files::git::repository_root;
use crate::reports::findings::Finding;
use crate::reports::outcomes::Outcome;
use crate::services::outcome_cache::OutcomeCache;

pub use self::inspect::inspect_file;
pub use self::plan::{GRAPH_CONTEXT_CHECKS, default_jobs};
use self::plan::{import_edges, selected_path_checks, sort_lpt};
pub use self::process::worker_main;
use self::workers::PathRun;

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

impl Execution<'_> {
    fn inspect_pending(&mut self, mut unchecked: Vec<String>) {
        if unchecked.is_empty() {
            return;
        }
        sort_lpt(&mut unchecked);
        let only = if self.cache.is_some() { &[] } else { self.only };
        let fresh = process::inspect_files(&unchecked, self.jobs, only, self.need_edges);
        for (path, outcome, digest) in fresh {
            if let (Some(store), Some(hash)) = (self.cache.as_mut(), digest) {
                store.insert_digest(&path, hash, outcome.clone());
            }
            self.outcomes.insert(path, outcome);
        }
        if let Some(store) = self.cache.as_mut() {
            let _ = store.save();
        }
    }

    fn hydrate(&mut self) {
        if let Some(store) = self.cache.as_mut() {
            store.hydrate_facts(&mut self.outcomes);
        }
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
        self.hydrate();
        let _graph_session = workers::seed_graph(&self.outcomes);
        let mut findings = workers::run_live_path_checks_serially(PathRun {
            checks: &selected,
            files: self.files,
            graph_files: self.graph_files,
            outcomes: &self.outcomes,
        });
        workers::filter_graph_findings(self.files, self.graph_files, &mut findings);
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
        cache,
        outcomes,
    };
    execution.inspect_pending(unchecked);
    execution.finish()
}
