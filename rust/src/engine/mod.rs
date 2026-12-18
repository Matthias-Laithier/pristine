mod facts;
mod inspect;
mod plan;
mod process;
mod workers;

use std::path::Path;

use rustc_hash::FxHashMap;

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

fn open_cache(cache_root: Option<&Path>) -> Option<OutcomeCache> {
    cache_root.map(OutcomeCache::open)
}

fn lookup(cache: &Option<OutcomeCache>, files: &[String], need_facts: bool) -> Lookup {
    match cache.as_ref() {
        Some(store) if need_facts => store.lookup_fast_batch(files),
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

    fn finish(self, selected: Vec<&'static crate::checks::definitions::PathCheck>) -> ExecutionResult {
        if selected.is_empty() && !self.need_edges {
            return self.result(Vec::new(), None);
        }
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
    cache_root: Option<&Path>,
    only: &[String],
    need_edges: bool,
    graph_files: Option<&[String]>,
) -> ExecutionResult {
    let selected = selected_path_checks(only);
    let need_facts = !selected.is_empty() || need_edges;
    let cache = open_cache(cache_root);
    let (outcomes, unchecked) = lookup(&cache, files, need_facts);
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
    execution.finish(selected)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::sync::atomic::{AtomicU64, Ordering};

    use crate::reports::findings::{Finding, Severity};
    use crate::reports::outcomes::{CheckedOutcome, Outcome};
    use crate::services::outcome_cache::OutcomeCache;

    use super::lookup;

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    fn with_temp_root(operation: impl FnOnce(&Path)) {
        let root = std::env::temp_dir().join(format!(
            "pristine-engine-cache-lookup-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        operation(&root);
        let _ = fs::remove_dir_all(&root);
    }

    fn seed_cached_app(root: &Path) -> Outcome {
        fs::write(root.join("app.py"), "import os\n").unwrap();
        let mut checked = CheckedOutcome::new(vec![Finding::code("app.py", 1, "STR-1", Severity::Warning, "long")]);
        checked.py_imports.push((1, 0, "os".to_string(), Vec::new()));
        let expected = Outcome::checked(checked);
        let mut cache = OutcomeCache::with_cwd_and_fingerprint(root, root, root.join("cache"), "toolchain-a");
        assert!(cache.insert("app.py", expected.clone()));
        assert!(cache.save());
        expected
    }

    fn opened(root: &Path) -> Option<OutcomeCache> {
        Some(OutcomeCache::with_cwd_and_fingerprint(
            root,
            root,
            root.join("cache"),
            "toolchain-a",
        ))
    }

    #[test]
    fn lookup_loads_facts_when_path_checks_need_them_and_misses_on_corrupt_store() {
        with_temp_root(|root| {
            let expected = seed_cached_app(root);
            let reopened = opened(root);
            let files = vec!["app.py".to_string()];

            let (full_hits, full_misses) = lookup(&reopened, &files, true);
            assert!(full_misses.is_empty());
            assert_eq!(full_hits.get("app.py"), Some(&expected));

            let (light_hits, light_misses) = lookup(&reopened, &files, false);
            assert!(light_misses.is_empty());
            let Outcome::Checked(checked) = light_hits.get("app.py").unwrap() else {
                panic!("expected checked light hit");
            };
            assert!(checked.py_imports.is_empty());

            let store_path = reopened.as_ref().unwrap().store_path().to_path_buf();
            fs::write(&store_path, b"corrupt").unwrap();
            let (hits, misses) = lookup(&opened(root), &files, true);
            assert!(hits.is_empty());
            assert_eq!(misses, files);
        });
    }
}
