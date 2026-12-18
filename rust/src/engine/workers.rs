use std::path::Path;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::checks::definitions::{PathCheck, PathCheckContext};
use crate::imports::python_statements::PythonImport;
use crate::imports::repository::graph::{
    SharedGraphSession, enter_shared_graph_session, seed_worker_imports, seed_worker_rust_imports,
};
use crate::imports::rust_imports::RustImport;
use crate::reports::findings::{Finding, FindingKind, Severity};
use crate::reports::outcomes::{CheckedOutcome, Outcome, PythonImportRecord, ScriptSpecifierRecord};
use crate::syntax::Language;

use super::plan::GRAPH_CONTEXT_CHECKS;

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

fn seed_imports(outcomes: &FxHashMap<String, Outcome>) {
    let seeds = collect_seeds(outcomes);
    if !seeds.python.is_empty() || !seeds.scripts.is_empty() {
        seed_worker_imports(seeds.python, seeds.scripts);
    }
    if !seeds.rust.is_empty() {
        seed_worker_rust_imports(seeds.rust);
    }
}

pub(super) fn seed_graph(outcomes: &FxHashMap<String, Outcome>) -> SharedGraphSession {
    let session = enter_shared_graph_session();
    seed_imports(outcomes);
    session
}

fn check_targets<'a>(check: &PathCheck, files: &'a [String], graph: Option<&'a [String]>) -> &'a [String] {
    match graph {
        Some(graph) if GRAPH_CONTEXT_CHECKS.contains(&check.check_id) => graph,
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

pub(super) fn run_live_path_checks_serially(run: PathRun<'_>) -> Vec<Finding> {
    run.checks
        .iter()
        .flat_map(|check| run_path_check(check, run.files, run.graph_files, run.outcomes))
        .collect()
}

pub(super) fn filter_graph_findings(files: &[String], graph_files: Option<&[String]>, findings: &mut Vec<Finding>) {
    if graph_files.is_none() {
        return;
    }
    let changed: FxHashSet<&str> = files.iter().map(String::as_str).collect();
    findings.retain(|finding| {
        finding.kind == FindingKind::Verification
            || !GRAPH_CONTEXT_CHECKS.contains(&finding.check_id.as_str())
            || changed.contains(finding.path.as_str())
    });
}
