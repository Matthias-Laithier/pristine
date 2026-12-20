use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::checks::definitions::{Fact, FindingScope, PathCheck, PathCheckContext, SOURCE_LANGUAGES};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::imports::edges::SourceFile;
use crate::imports::repository::graph::repository_import_graph_arc;
use crate::imports::repository::session::ImportGraph;
use crate::reports::findings::{Finding, Severity};
use crate::reports::outcomes::Outcome;

mod facts;
mod graph;
#[cfg(test)]
mod inline_tests;
mod resolve;
#[cfg(test)]
mod tests;

const CHECK_ID: &str = "TEST-9";
const MESSAGE: &str =
    "production module is not imported directly or transitively by any test; add behavioral tests covering it";

pub const CHECK: PathCheck = PathCheck {
    languages: SOURCE_LANGUAGES,
    check_id: CHECK_ID,
    anchor: FindingScope::FileWithLine,
    facts: &[Fact::Graph],
    title: "Untested Production Modules",
    summary: "Production modules (20+ non-blank lines) unreachable through imports from a test in the same ecosystem. \
              Rust test roots include inline tests and test-gated `mod tests;` declarations. Ecosystems without test \
              roots are skipped. Pure barrels, types.py, schemas.py, .d.ts, paths.py, \
              __main__.py, conftest.py, migrations, stories, generated files, and Rust build.rs, benches/, examples/, and \
              test_helpers/test_util* support files are exempt.",
    run,
};

#[cfg(test)]
const RUST_UNTESTED_MODULE: &str = concat!(
    "pub fn step_01(v: u64) -> u64 { v + 1 }\n",
    "pub fn step_02(v: u64) -> u64 { v + 2 }\n",
    "pub fn step_03(v: u64) -> u64 { v + 3 }\n",
    "pub fn step_04(v: u64) -> u64 { v + 4 }\n",
    "pub fn step_05(v: u64) -> u64 { v + 5 }\n",
    "pub fn step_06(v: u64) -> u64 { v + 6 }\n",
    "pub fn step_07(v: u64) -> u64 { v + 7 }\n",
    "pub fn step_08(v: u64) -> u64 { v + 8 }\n",
    "pub fn step_09(v: u64) -> u64 { v + 9 }\n",
    "pub fn step_10(v: u64) -> u64 { v + 10 }\n",
    "pub fn step_11(v: u64) -> u64 { v + 11 }\n",
    "pub fn step_12(v: u64) -> u64 { v + 12 }\n",
    "pub fn step_13(v: u64) -> u64 { v + 13 }\n",
    "pub fn step_14(v: u64) -> u64 { v + 14 }\n",
    "pub fn step_15(v: u64) -> u64 { v + 15 }\n",
    "pub fn step_16(v: u64) -> u64 { v + 16 }\n",
    "pub fn step_17(v: u64) -> u64 { v + 17 }\n",
    "pub fn step_18(v: u64) -> u64 { v + 18 }\n",
    "pub fn step_19(v: u64) -> u64 { v + 19 }\n",
    "pub fn step_20(v: u64) -> u64 { v + 20 }\n",
    "pub fn step_21(v: u64) -> u64 { v + 21 }\n",
    "pub fn step_22(v: u64) -> u64 { v + 22 }\n",
);

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::path(
    "src/untested.rs",
    &[
        ("src/lib.rs", "pub mod covered;\npub mod untested;\n"),
        (
            "src/covered.rs",
            "pub fn step_01(v: u64) -> u64 { v + 1 }\n#[test]\nfn smoke() { assert_eq!(step_01(1), 2); }\n",
        ),
        ("src/untested.rs", RUST_UNTESTED_MODULE),
    ],
));

struct Coverage<'a> {
    sources: &'a FxHashMap<String, SourceFile>,
    test_paths: &'a FxHashSet<String>,
    reachable: &'a FxHashSet<String>,
    tested: &'a FxHashSet<&'static str>,
}

use facts::{PYTHON_ECOSYSTEM, PYTHON_SUFFIX, RUST_ECOSYSTEM, SCRIPT_ECOSYSTEM};

impl Coverage<'_> {
    fn candidate(&self, path: &str) -> bool {
        self.sources.contains_key(path)
            && !self.reachable.contains(path)
            && !self.test_paths.contains(path)
            && in_tested_ecosystem(path, self.tested)
    }
}

fn in_tested_ecosystem(path: &str, tested: &FxHashSet<&str>) -> bool {
    let ecosystem = facts::ecosystem(path);
    if ecosystem == Some(RUST_ECOSYSTEM) {
        return tested.contains(RUST_ECOSYSTEM);
    }
    let (has_python, has_script) = (tested.contains(PYTHON_ECOSYSTEM), tested.contains(SCRIPT_ECOSYSTEM));
    if !has_python && !has_script {
        return false;
    }
    if has_python && has_script {
        return true;
    }
    let foreign = path.ends_with(PYTHON_SUFFIX) != has_python;
    !foreign || ecosystem.is_some_and(|ecosystem| tested.contains(ecosystem))
}

fn untested_paths(paths: &[String], coverage: &Coverage<'_>) -> Vec<String> {
    let mut migrations = FxHashMap::default();
    let mut seen = FxHashSet::default();
    let candidates: Vec<&str> = paths
        .iter()
        .map(String::as_str)
        .filter(|path| coverage.candidate(path) && seen.insert(*path))
        .filter(|path| !facts::is_path_exempt(path, &mut migrations))
        .collect();
    let mut untested: Vec<String> = if candidates.len() >= 8 {
        candidates
            .par_iter()
            .filter(|&&path| !facts::is_content_exempt(path, &coverage.sources[path]))
            .map(|&path| path.to_string())
            .collect()
    } else {
        candidates
            .iter()
            .filter(|&&path| !facts::is_content_exempt(path, &coverage.sources[path]))
            .map(|&path| path.to_string())
            .collect()
    };
    untested.sort_unstable();
    untested
}

fn evaluate_with_outcomes(
    paths: &[String],
    graph: &ImportGraph,
    outcomes: &FxHashMap<String, Outcome>,
) -> Vec<Finding> {
    let mut directory_tests = FxHashMap::default();
    let test_paths = graph::test_roots(graph, outcomes, &mut directory_tests);
    let files = graph::sorted_files(&test_paths);
    let tested: FxHashSet<&str> = files.iter().filter_map(|path| facts::ecosystem(path)).collect();
    if tested.is_empty() {
        return Vec::new();
    }
    let reachable = graph::reachable_from(&files, graph);
    let coverage = Coverage {
        sources: &graph.sources,
        test_paths: &test_paths,
        reachable: &reachable,
        tested: &tested,
    };
    untested_paths(paths, &coverage)
        .into_iter()
        .map(|path| Finding::code(path, 1, CHECK_ID, Severity::Warning, MESSAGE))
        .collect()
}

#[cfg(test)]
fn evaluate(paths: &[String], graph: &ImportGraph) -> Vec<Finding> {
    evaluate_with_outcomes(paths, graph, &FxHashMap::default())
}

fn run(context: &PathCheckContext<'_>) -> Vec<Finding> {
    let graph = repository_import_graph_arc(context.graph_files.unwrap_or(context.files));
    evaluate_with_outcomes(context.files, &graph, context.outcomes)
}
