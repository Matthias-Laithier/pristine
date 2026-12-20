use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::checks::definitions::{Fact, PathCheck, PathCheckContext};
use crate::checks::registry::path_checks;
use crate::files::git::{SharedLsFilesCache, attach_ls_files_cache, current_ls_files_cache};
use crate::files::paths::{SharedFileStats, attach_fresh_stats, current_fresh_stats};
use crate::imports::python_statements::PythonImport;
use crate::imports::repository::graph::{
    SharedGraphSession, enter_shared_graph_session, seed_all_worker_imports, seed_graph_cache_root,
};
use crate::imports::rust_imports::RustImport;
use crate::reports::findings::{Finding, FindingKind, Severity};
use crate::reports::outcomes::{CheckedOutcome, Outcome, PythonImportRecord, ScriptSpecifierRecord};
use crate::syntax::Language;

#[derive(Default)]
struct ImportSeeds {
    python: FxHashMap<String, Vec<PythonImport>>,
    scripts: FxHashMap<String, Vec<ScriptSpecifierRecord>>,
    rust: FxHashMap<String, Vec<RustImport>>,
}

pub(super) struct PathRun<'a> {
    pub(super) checks: &'a [&'a PathCheck],
    pub(super) files: &'a [String],
    pub(super) graph_files: Option<&'a [String]>,
    pub(super) outcomes: &'a FxHashMap<String, Outcome>,
}

fn python_import(record: &PythonImportRecord) -> PythonImport {
    let (line, level, module, names) = record;
    PythonImport {
        line: *line,
        level: *level,
        module: module.clone(),
        names: names.clone(),
    }
}

fn seed_one(path: &str, checked: &CheckedOutcome, seeds: &mut ImportSeeds) {
    if path.ends_with(".py") {
        let imports = checked.py_imports.iter().map(python_import).collect();
        seeds.python.insert(path.to_string(), imports);
    } else if path.ends_with(".rs") {
        seeds.rust.insert(path.to_string(), checked.rust_imports.clone());
    } else if Language::from_path(Path::new(path)).is_some_and(Language::is_script) {
        seeds.scripts.insert(path.to_string(), checked.script_specs.clone());
    }
}

fn collect_seeds(outcomes: &FxHashMap<String, Outcome>) -> ImportSeeds {
    let mut seeds = ImportSeeds::default();
    for (path, outcome) in outcomes {
        let Outcome::Checked(checked) = outcome else {
            continue;
        };
        seed_one(path, checked, &mut seeds);
    }
    seeds
}

pub(super) fn seed_graph(outcomes: &FxHashMap<String, Outcome>, cache_root: Option<&Path>) -> SharedGraphSession {
    let session = enter_shared_graph_session();
    cache_root.into_iter().for_each(seed_graph_cache_root);
    let seeds = collect_seeds(outcomes);
    if !seeds.python.is_empty() || !seeds.scripts.is_empty() || !seeds.rust.is_empty() {
        seed_all_worker_imports(seeds.python, seeds.scripts, seeds.rust);
    }
    session
}

fn check_targets<'a>(check: &PathCheck, files: &'a [String], graph: Option<&'a [String]>) -> &'a [String] {
    match graph {
        Some(graph) if check.facts.contains(&Fact::Graph) => graph,
        _ => files,
    }
}

fn path_panic(check_id: &str) -> Finding {
    Finding::verification(
        ".",
        1,
        check_id,
        Severity::Warning,
        format!("path check {check_id} failed (panic)"),
    )
}

fn run_path_check(
    check: &PathCheck,
    files: &[String],
    graph_files: Option<&[String]>,
    outcomes: &FxHashMap<String, Outcome>,
) -> Vec<Finding> {
    let targets = check_targets(check, files, graph_files);
    let ctx = PathCheckContext {
        files: targets,
        outcomes,
        graph_files,
    };
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (check.run)(&ctx))) {
        Ok(found) => found,
        Err(_) => vec![path_panic(check.check_id)],
    }
}

fn check_order(checks: &[&PathCheck]) -> Vec<usize> {
    let first = checks.iter().position(|check| check.facts.contains(&Fact::Graph));
    let non_graph = (0..checks.len()).filter(|&index| !checks[index].facts.contains(&Fact::Graph));
    let rest_graph =
        (0..checks.len()).filter(|&index| checks[index].facts.contains(&Fact::Graph) && Some(index) != first);
    first.into_iter().chain(non_graph).chain(rest_graph).collect()
}

struct PathPool<'a> {
    run: &'a PathRun<'a>,
    order: Vec<usize>,
    next: AtomicUsize,
    slots: Vec<OnceLock<Vec<Finding>>>,
    ls_files: Option<SharedLsFilesCache>,
    file_stats: Option<SharedFileStats>,
}

impl PathPool<'_> {
    fn drain(&self) {
        let _ls = attach_ls_files_cache(self.ls_files.clone());
        let _stats = attach_fresh_stats(self.file_stats.clone());
        while let Some(&index) = self.order.get(self.next.fetch_add(1, Ordering::Relaxed)) {
            if let Some(check) = self.run.checks.get(index) {
                let found = run_path_check(check, self.run.files, self.run.graph_files, self.run.outcomes);
                let _ = self.slots[index].set(found);
            }
        }
    }

    fn spawn_workers<'a>(&'a self, scope: &'a thread::Scope<'a, '_>, count: usize) {
        let _ = (0..count)
            .take_while(|_| thread::Builder::new().spawn_scoped(scope, || self.drain()).is_ok())
            .count();
    }
}

pub(super) fn run_live_path_checks(run: PathRun<'_>, jobs: usize) -> Vec<Finding> {
    let workers = jobs.min(run.checks.len());
    if workers <= 1 {
        return run
            .checks
            .iter()
            .flat_map(|check| run_path_check(check, run.files, run.graph_files, run.outcomes))
            .collect();
    }
    let pool = PathPool {
        run: &run,
        order: check_order(run.checks),
        next: AtomicUsize::new(0),
        slots: (0..run.checks.len()).map(|_| OnceLock::new()).collect(),
        ls_files: current_ls_files_cache(),
        file_stats: current_fresh_stats(),
    };
    thread::scope(|scope| {
        pool.spawn_workers(scope, workers - 1);
        pool.drain();
    });
    pool.slots
        .into_iter()
        .zip(run.checks)
        .flat_map(|(slot, check)| slot.into_inner().unwrap_or_else(|| vec![path_panic(check.check_id)]))
        .collect()
}

pub(super) fn filter_graph_findings(files: &[String], graph_files: Option<&[String]>, findings: &mut Vec<Finding>) {
    if graph_files.is_none() {
        return;
    }
    let graph_ids: FxHashSet<_> = path_checks()
        .iter()
        .filter(|check| check.facts.contains(&Fact::Graph))
        .map(|check| check.check_id)
        .collect();
    let changed: FxHashSet<&str> = files.iter().map(String::as_str).collect();
    findings.retain(|finding| {
        finding.kind == FindingKind::Verification
            || !graph_ids.contains(finding.check_id.as_str())
            || changed.contains(finding.path.as_str())
    });
}

#[cfg(test)]
#[path = "workers_tests.rs"]
mod tests;
