use rustc_hash::{FxHashMap, FxHashSet};

use crate::checks::definitions::PathCheckContext;
use crate::imports::edges::SourceFile;
use crate::imports::repository::graph::repository_import_graph_arc;
use crate::imports::repository::session::ImportGraph;
use crate::reports::findings::{Finding, Severity};

mod facts;
mod graph;
mod resolve;
#[cfg(test)]
mod tests;

const CHECK_ID: &str = "TEST-9";
const MESSAGE: &str =
    "production module is not imported directly or transitively by any test; add behavioral tests covering it";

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
    let mut untested: Vec<String> = paths
        .iter()
        .filter(|path| coverage.candidate(path) && seen.insert((*path).clone()))
        .filter(|path| !facts::is_exempt(path, &coverage.sources[path.as_str()], &mut migrations))
        .cloned()
        .collect();
    untested.sort();
    untested
}

fn evaluate(paths: &[String], graph: &ImportGraph) -> Vec<Finding> {
    let mut directory_tests = FxHashMap::default();
    let test_paths = graph::test_roots(graph, &mut directory_tests);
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

pub(super) fn run(context: &PathCheckContext<'_>) -> Vec<Finding> {
    let graph = repository_import_graph_arc(context.graph_files.unwrap_or(context.files));
    evaluate(context.files, &graph)
}
