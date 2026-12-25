mod facts;
mod inspect;
mod plan;
mod process;
mod scheduling;
mod workers;

use std::path::Path;

use rustc_hash::FxHashMap;

use crate::checks::definitions::PathCheck;
use crate::reports::findings::Finding;
use crate::reports::outcomes::Outcome;
use crate::services::outcome_cache::OutcomeCache;
use crate::services::path_cache::PathCheckCache;

pub use self::inspect::inspect_file;
pub use self::plan::{default_jobs, needs_repository_graph};
use self::plan::{has_transient_failure, import_edges, is_deterministic_parse_error, selected_path_checks};
pub use self::process::worker_main;
use self::scheduling::sort_lpt;
use self::workers::PathRun;

const MAX_WARM_PARSE_ERROR_RECHECK: usize = 512;

pub struct ExecutionResult {
    pub outcomes: FxHashMap<String, Outcome>,
    pub path_findings: Vec<Finding>,
    pub edges: Option<Vec<crate::reports::triage::DependencyEdge>>,
}

pub struct Workers {
    pub jobs: usize,
    pub in_process: bool,
}

struct Execution<'a> {
    files: &'a [String],
    only: &'a [String],
    need_edges: bool,
    graph_files: Option<&'a [String]>,
    workers: Workers,
    cache_root: Option<&'a Path>,
    cache: Option<OutcomeCache>,
    outcomes: FxHashMap<String, Outcome>,
}

type Lookup = (FxHashMap<String, Outcome>, Vec<String>);
type Checks<'a> = &'a [&'static PathCheck];
type OpenCaches = (Option<OutcomeCache>, Option<PathCheckCache>);

impl Execution<'_> {
    fn lookup(&mut self, need_facts: bool) -> Lookup {
        self.cache.as_mut().map_or_else(
            || (FxHashMap::default(), self.files.to_vec()),
            |store| store.take_fast_batch(self.files, need_facts, self.only.is_empty()),
        )
    }

    fn inspect_pending(&mut self, mut unchecked: Vec<String>) {
        if unchecked.is_empty() {
            return;
        }
        sort_lpt(&mut unchecked);
        let write_cache = self.cache.is_some() && self.only.is_empty();
        let inspected_at_ns = OutcomeCache::now_ns();
        let w = &self.workers;
        let fresh = process::inspect_files(&unchecked, w.jobs, self.only, self.need_edges, w.in_process);
        if write_cache && let Some(store) = self.cache.as_mut() {
            let batch: Vec<(&str, [u8; 32], &Outcome)> = fresh
                .iter()
                .filter_map(|(path, outcome, digest)| Some((path.as_str(), (*digest)?, outcome)))
                .collect();
            store.insert_digests_batch(&batch, inspected_at_ns);
            let _ = store.save();
        }
        self.outcomes.reserve(fresh.len());
        for (path, outcome, _) in fresh {
            self.outcomes.insert(path, outcome);
        }
    }

    fn finish_live(self, selected: Checks<'_>, path_cache: Option<PathCheckCache>) -> ExecutionResult {
        let _graph_session = workers::needs_graph_seed(selected, self.need_edges)
            .then(|| workers::seed_graph(&self.outcomes, self.cache_root));
        let run = PathRun {
            checks: selected,
            files: self.files,
            graph_files: self.graph_files,
            outcomes: &self.outcomes,
        };
        let mut path_findings = workers::run_live_path_checks(run, self.workers.jobs);
        workers::filter_graph_findings(self.files, self.graph_files, &mut path_findings);
        if !has_transient_failure(&self.outcomes) {
            let _ = path_cache.map(|cache| cache.save(&path_findings));
        }
        let edges = import_edges(self.files, self.graph_files, self.need_edges);
        ExecutionResult {
            outcomes: self.outcomes,
            path_findings,
            edges,
        }
    }

    fn recheck_parse_errors(&self, pending: &[String]) -> Option<Vec<(String, Outcome)>> {
        if pending.len() > MAX_WARM_PARSE_ERROR_RECHECK {
            return None;
        }
        let fresh = process::inspect_files(pending, self.workers.jobs, self.only, self.need_edges, true);
        fresh
            .iter()
            .all(|(_, outcome, _)| is_deterministic_parse_error(outcome))
            .then(|| fresh.into_iter().map(|(path, outcome, _)| (path, outcome)).collect())
    }

    fn try_warm_path_hit(&mut self, path_cache: Option<&PathCheckCache>) -> Option<ExecutionResult> {
        let path_findings = path_cache.and_then(PathCheckCache::load)?;
        let (mut outcomes, pending) = self.lookup(false);
        if has_transient_failure(&outcomes) {
            return None;
        }
        if !pending.is_empty() {
            outcomes.extend(self.recheck_parse_errors(&pending)?);
        }
        Some(ExecutionResult {
            outcomes,
            path_findings,
            edges: None,
        })
    }

    fn run(mut self, selected: Checks<'_>, need_facts: bool, path_cache: Option<PathCheckCache>) -> ExecutionResult {
        if let Some(hit) = self.try_warm_path_hit(path_cache.as_ref()) {
            return hit;
        }
        let (outcomes, unchecked) = self.lookup(need_facts);
        self.outcomes = outcomes;
        self.inspect_pending(unchecked);
        if selected.is_empty() && !self.need_edges {
            return ExecutionResult {
                outcomes: self.outcomes,
                path_findings: Vec::new(),
                edges: None,
            };
        }
        self.finish_live(selected, path_cache)
    }
}

fn open_caches(cache_root: Option<&Path>, files: &[String], selected: Checks<'_>, eligible: bool) -> OpenCaches {
    let Some(root) = cache_root else { return (None, None) };
    if !eligible {
        return (Some(OutcomeCache::open(root)), None);
    }
    let check_ids: Vec<&str> = selected.iter().map(|check| check.check_id).collect();
    std::thread::scope(|scope| {
        let handle = scope.spawn(|| OutcomeCache::open(root));
        let path_cache = PathCheckCache::open(root, files, &check_ids);
        let cache = handle.join().unwrap_or_else(|e| std::panic::resume_unwind(e));
        (Some(cache), path_cache)
    })
}

pub fn execute_checks(
    files: &[String],
    workers: Workers,
    cache_root: Option<&Path>,
    allow_path_cache: bool,
    only: &[String],
    need_edges: bool,
    graph_files: Option<&[String]>,
) -> ExecutionResult {
    let selected = selected_path_checks(only);
    let need_facts = need_edges || selected.iter().any(|check| !check.facts.is_empty());
    let eligible = allow_path_cache && only.is_empty() && graph_files.is_none() && !need_edges && !selected.is_empty();
    let (cache, path_cache) = open_caches(cache_root, files, &selected, eligible);
    let execution = Execution {
        files,
        only,
        need_edges,
        graph_files,
        workers: Workers {
            jobs: workers.jobs.max(1),
            ..workers
        },
        cache_root,
        cache,
        outcomes: FxHashMap::default(),
    };
    execution.run(&selected, need_facts, path_cache)
}

#[cfg(test)]
mod test_fixture;
#[cfg(test)]
pub(crate) use self::test_fixture::run_path_fixture;

#[cfg(test)]
mod tests;
