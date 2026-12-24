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
use self::plan::{import_edges, selected_path_checks};
pub use self::process::worker_main;
use self::scheduling::sort_lpt;
use self::workers::PathRun;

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
    jobs: usize,
    in_process: bool,
    cache_root: Option<&'a Path>,
    cache: Option<OutcomeCache>,
    outcomes: FxHashMap<String, Outcome>,
}

type Lookup = (FxHashMap<String, Outcome>, Vec<String>);

#[cfg(test)]
fn lookup(cache: &Option<OutcomeCache>, files: &[String], need_facts: bool) -> Lookup {
    match cache.as_ref() {
        Some(store) if need_facts => store.lookup_fast_batch(files),
        Some(store) => store.lookup_fast_light_batch(files),
        None => (FxHashMap::default(), files.to_vec()),
    }
}

fn lookup_for_execution(
    cache: &mut Option<OutcomeCache>,
    files: &[String],
    need_facts: bool,
    may_save: bool,
) -> Lookup {
    cache.as_mut().map_or_else(
        || (FxHashMap::default(), files.to_vec()),
        |store| store.take_fast_batch(files, need_facts, may_save),
    )
}

impl Execution<'_> {
    fn writes_complete_cache(&self) -> bool {
        self.cache.is_some() && self.only.is_empty()
    }

    fn inspect_pending(&mut self, mut unchecked: Vec<String>) {
        if unchecked.is_empty() {
            return;
        }
        sort_lpt(&mut unchecked);
        let write_cache = self.writes_complete_cache();
        let inspected_at_ns = OutcomeCache::now_ns();
        let fresh = process::inspect_files(&unchecked, self.jobs, self.only, self.need_edges, self.in_process);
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

    fn finish_live(self, selected: &[&'static PathCheck], path_cache: Option<PathCheckCache>) -> ExecutionResult {
        let _graph_session = workers::needs_graph_seed(selected, self.need_edges)
            .then(|| workers::seed_graph(&self.outcomes, self.cache_root));
        let run = PathRun {
            checks: selected,
            files: self.files,
            graph_files: self.graph_files,
            outcomes: &self.outcomes,
        };
        let mut path_findings = workers::run_live_path_checks(run, self.jobs);
        workers::filter_graph_findings(self.files, self.graph_files, &mut path_findings);
        let _ = path_cache.map(|cache| cache.save(&path_findings));
        let edges = import_edges(self.files, self.graph_files, self.need_edges);
        ExecutionResult {
            outcomes: self.outcomes,
            path_findings,
            edges,
        }
    }

    fn finish(self, selected: Vec<&'static PathCheck>) -> ExecutionResult {
        let empty = selected.is_empty() && !self.need_edges;
        let path_cache = (!empty).then(|| self.open_path_cache(&selected)).flatten();
        let cached = if empty {
            Some(Vec::new())
        } else {
            path_cache.as_ref().and_then(PathCheckCache::load)
        };
        if let Some(path_findings) = cached {
            return ExecutionResult {
                outcomes: self.outcomes,
                path_findings,
                edges: None,
            };
        }
        self.finish_live(&selected, path_cache)
    }

    fn open_path_cache(&self, selected: &[&'static PathCheck]) -> Option<PathCheckCache> {
        let root = self.cache_root?;
        if !self.only.is_empty() || self.graph_files.is_some() || self.need_edges || selected.is_empty() {
            return None;
        }
        let check_ids: Vec<&str> = selected.iter().map(|check| check.check_id).collect();
        PathCheckCache::open(root, self.files, &check_ids)
    }
}

pub fn execute_checks(
    files: &[String],
    workers: Workers,
    cache_root: Option<&Path>,
    only: &[String],
    need_edges: bool,
    graph_files: Option<&[String]>,
) -> ExecutionResult {
    let selected = selected_path_checks(only);
    let need_facts = need_edges || selected.iter().any(|check| !check.facts.is_empty());
    let mut cache = cache_root.map(OutcomeCache::open);
    let (outcomes, unchecked) = lookup_for_execution(&mut cache, files, need_facts, only.is_empty());
    let jobs = workers.jobs.max(1);
    let mut execution = Execution {
        files,
        only,
        need_edges,
        graph_files,
        jobs,
        in_process: workers.in_process,
        cache_root,
        cache,
        outcomes,
    };
    execution.inspect_pending(unchecked);
    execution.finish(selected)
}

#[cfg(test)]
pub(crate) fn run_path_fixture(files: &[String], check: &crate::checks::definitions::PathCheck) -> Vec<Finding> {
    let mut plan = plan::FilePlan::default();
    plan.select(vec![check.check_id.to_string()], false);
    let needs = plan::FactNeeds::from_facts(check.facts, false);
    let outcomes = files
        .iter()
        .map(|path| {
            let (outcome, _) = inspect::inspect_file_impl(path, &mut plan, needs);
            assert!(!matches!(outcome, Outcome::Unchecked(_)), "{path}: {outcome:?}");
            (path.clone(), outcome)
        })
        .collect();
    let _session = workers::seed_graph(&outcomes, None);
    workers::run_live_path_checks(
        PathRun {
            checks: &[check],
            files,
            graph_files: None,
            outcomes: &outcomes,
        },
        1,
    )
}

#[cfg(test)]
mod tests;
