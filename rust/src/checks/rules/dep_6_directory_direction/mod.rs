mod cycles;
#[cfg(test)]
mod tests;

use std::path::Path;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::checks::definitions::{Fact, FindingScope, PathCheck, PathCheckContext};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::files::path_roles::{PYTEST_CONFTEST, TEST_FILE_NAME, holds_test_material, is_test_path};
use crate::files::paths::{is_ancestor, rpartition};
use crate::imports::barrels::{SCRIPT_INDEX_NAMES, is_pure_barrel_source};
use crate::imports::cycles::cyclic_components;
use crate::imports::edges::ImportEdge;
use crate::imports::repository::graph::repository_import_graph_arc;
use crate::imports::repository::session::ImportGraph;
use crate::reports::findings::Finding;
use cycles::{CHECK_ID, Directories, PartitionedEdges, ancestor_pair_finding, directory_cycle_finding};

pub const CHECK: PathCheck = PathCheck {
    languages: crate::checks::definitions::SOURCE_LANGUAGES,
    check_id: CHECK_ID,
    anchor: FindingScope::FileWithLine,
    facts: &[Fact::Graph],
    title: "Unidirectional Directory Imports",
    summary: concat!(
        "Mutual or cyclic import dependencies between non-ancestor directories and bidirectional parent-child directory coupling in Python, JS, TS, and Rust (excluding pure barrels and acyclic top-down layered flows). ",
        "Catches cross-directory back-imports even when no single-file cycle exists. Tests are exempt."
    ),
    run: run_directory_direction,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::path(
    "src/alpha/a.rs",
    &[
        ("src/lib.rs", "pub mod alpha;\npub mod beta;\n"),
        ("src/alpha/mod.rs", "pub mod a;\npub mod d;\n"),
        (
            "src/alpha/a.rs",
            "use crate::beta::b::step;\npub fn run(v: u64) -> u64 { step(v) }\n",
        ),
        ("src/alpha/d.rs", "pub fn leaf(v: u64) -> u64 { v + 1 }\n"),
        ("src/beta/mod.rs", "pub mod b;\npub mod c;\n"),
        ("src/beta/b.rs", "pub fn step(v: u64) -> u64 { v + 2 }\n"),
        (
            "src/beta/c.rs",
            "use crate::alpha::d::leaf;\npub fn back(v: u64) -> u64 { leaf(v) }\n",
        ),
    ],
));

fn production_directories(paths: &[String], barrels: &mut FxHashSet<String>) -> Directories {
    let mut tests = FxHashMap::default();
    let mut result = Directories::default();
    for path in paths {
        let (directory, slash, name) = rpartition(path, '/');
        let test_file = ((name.is_empty() || name == ".") && is_test_path(Path::new(path)))
            || name == PYTEST_CONFTEST
            || ((name.contains("test") || name.contains(".spec.")) && TEST_FILE_NAME.is_match(name));
        let in_tests = tests
            .entry(directory.to_string())
            .or_insert_with(|| directory.split('/').any(holds_test_material));
        if test_file || *in_tests {
            continue;
        }
        let stripped = directory.trim_end_matches('/');
        let output = if !stripped.is_empty() {
            stripped.to_string()
        } else if directory.is_empty() {
            ".".to_string()
        } else {
            format!("{directory}{slash}")
        };
        result.insert(path.clone(), output);
        if SCRIPT_INDEX_NAMES.contains(&name) {
            barrels.insert(path.clone());
        }
    }
    result
}

fn insert_pair(partitioned: &mut PartitionedEdges, source: &str, target: &str, edge: &ImportEdge) {
    let pair = (source.to_string(), target.to_string());
    if is_ancestor(source, target) || is_ancestor(target, source) {
        partitioned.ancestor_pairs.entry(pair).or_default().push(edge.clone());
    } else {
        partitioned
            .graph
            .entry(source.to_string())
            .or_default()
            .push(target.to_string());
        partitioned.by_pair.entry(pair).or_default().push(edge.clone());
    }
}

fn partition_edges(edges: &[ImportEdge], directories: &Directories, barrels: &FxHashSet<String>) -> PartitionedEdges {
    let mut partitioned = PartitionedEdges::default();
    for edge in edges.iter().filter(|edge| !barrels.contains(&edge.source)) {
        let (Some(source_directory), Some(target_directory)) =
            (directories.get(&edge.source), directories.get(&edge.target))
        else {
            continue;
        };
        if source_directory == target_directory {
            partitioned
                .same_directory
                .entry(edge.source.clone())
                .or_default()
                .insert(edge.target.clone());
            continue;
        }
        insert_pair(&mut partitioned, source_directory, target_directory, edge);
    }
    for targets in partitioned.graph.values_mut() {
        targets.sort();
        targets.dedup();
    }
    partitioned
}

fn extend_barrels(repository: &ImportGraph, directories: &Directories, barrels: &mut FxHashSet<String>) {
    barrels.extend(
        repository
            .edges
            .iter()
            .flat_map(|edge| [&edge.source, &edge.target])
            .filter(|path| {
                directories.contains_key(*path)
                    && path.ends_with("__init__.py")
                    && repository.sources.get(*path).is_some_and(is_pure_barrel_source)
            })
            .cloned(),
    );
}

fn cycle_findings(
    partitioned: &PartitionedEdges,
    checked_directories: &FxHashSet<String>,
    checked: &FxHashSet<String>,
) -> Vec<Finding> {
    let mut components = cyclic_components(&partitioned.graph);
    components.sort_by_key(|component| component.iter().min().cloned());
    components
        .iter()
        .filter(|component| !component.is_disjoint(checked_directories))
        .filter_map(|component| directory_cycle_finding(component, &partitioned.graph, &partitioned.by_pair, checked))
        .collect()
}

fn detect_directory_direction(checked_paths: &[String], graph_paths: &[String]) -> Vec<Finding> {
    let mut barrels = FxHashSet::default();
    let mut directories = production_directories(checked_paths, &mut barrels);
    if directories.is_empty() {
        return Vec::new();
    }
    let checked: FxHashSet<String> = checked_paths.iter().cloned().collect();
    let checked_directories: FxHashSet<String> = directories.values().cloned().collect();
    let repository = repository_import_graph_arc(graph_paths);
    let extra: Vec<String> = repository
        .sources
        .keys()
        .filter(|path| !checked.contains(*path))
        .cloned()
        .collect();
    directories.extend(production_directories(&extra, &mut barrels));
    extend_barrels(&repository, &directories, &mut barrels);
    let partitioned = partition_edges(&repository.edges, &directories, &barrels);
    let mut findings = cycle_findings(&partitioned, &checked_directories, &checked);
    let mut keys: Vec<_> = partitioned.ancestor_pairs.keys().collect();
    keys.sort();
    findings.extend(keys.into_iter().filter_map(|(parent, child)| {
        ancestor_pair_finding(&partitioned, parent, child, &checked_directories, &checked)
    }));
    findings
}

fn run_directory_direction(context: &PathCheckContext<'_>) -> Vec<Finding> {
    detect_directory_direction(context.files, context.graph_files.unwrap_or(context.files))
}
