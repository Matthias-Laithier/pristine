use std::collections::VecDeque;
use std::path::Path;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::checks::definitions::{PathCheck, PathCheckContext};
use crate::files::path_roles::{PYTEST_CONFTEST, TEST_FILE_NAME, holds_test_material, is_test_path};
use crate::files::paths::{is_ancestor, rpartition};
use crate::imports::barrels::{SCRIPT_INDEX_NAMES, is_pure_barrel_source};
use crate::imports::cycles::{DependencyGraph, cyclic_components, shortest_cycle};
use crate::imports::edges::ImportEdge;
use crate::imports::repository::graph::repository_import_graph;
use crate::reports::findings::{Finding, Severity};

const CHECK_ID: &str = "DEP-6";
const DIRECTION_FIX: &str = "keep imports flowing one way from broader modules to more specific ones; extract shared contracts into a lower-level directory or invert one dependency through an interface";

type Directories = FxHashMap<String, String>;
type PairEdges = FxHashMap<(String, String), Vec<ImportEdge>>;
type SameDirectory = FxHashMap<String, FxHashSet<String>>;

struct PartitionedEdges {
    graph: DependencyGraph,
    by_pair: PairEdges,
    ancestor_pairs: PairEdges,
    same_directory: SameDirectory,
}

fn test_directory(directory: &str) -> bool {
    directory.split('/').any(holds_test_material)
}

fn production_directories(paths: &[String], barrels: &mut FxHashSet<String>) -> Directories {
    let mut tests = FxHashMap::default();
    let mut result = Directories::default();
    for path in paths {
        let (directory, slash, name) = rpartition(path, '/');
        if (name.is_empty() || name == ".") && is_test_path(Path::new(path)) {
            continue;
        }
        if name == PYTEST_CONFTEST
            || ((name.contains("test") || name.contains(".spec.")) && TEST_FILE_NAME.is_match(name))
        {
            continue;
        }
        let in_tests = tests
            .entry(directory.to_string())
            .or_insert_with(|| test_directory(directory));
        if *in_tests {
            continue;
        }
        let stripped = directory.trim_end_matches('/');
        let output = if !stripped.is_empty() {
            stripped.to_string()
        } else {
            let rooted = format!("{directory}{slash}");
            if rooted.is_empty() { ".".to_string() } else { rooted }
        };
        result.insert(path.clone(), output);
        if SCRIPT_INDEX_NAMES.contains(&name) {
            barrels.insert(path.clone());
        }
    }
    result
}

fn partition_edges(edges: &[ImportEdge], directories: &Directories, barrels: &FxHashSet<String>) -> PartitionedEdges {
    let mut by_pair = PairEdges::default();
    let mut ancestor_pairs = PairEdges::default();
    let mut same_directory = SameDirectory::default();
    let mut cross_directory: FxHashMap<String, FxHashMap<String, Vec<ImportEdge>>> = FxHashMap::default();
    for edge in edges {
        let source = &edge.source;
        let target = &edge.target;
        if barrels.contains(source) {
            continue;
        }
        let (Some(source_directory), Some(target_directory)) = (directories.get(source), directories.get(target))
        else {
            continue;
        };
        if source_directory == target_directory {
            same_directory.entry(source.clone()).or_default().insert(target.clone());
        } else {
            cross_directory
                .entry(source_directory.clone())
                .or_default()
                .entry(target_directory.clone())
                .or_default()
                .push(edge.clone());
        }
    }
    let mut graph = DependencyGraph::default();
    for (source, targets) in cross_directory {
        for (target, pair) in targets {
            if is_ancestor(&source, &target) || is_ancestor(&target, &source) {
                ancestor_pairs.insert((source.clone(), target.clone()), pair);
            } else {
                graph.entry(source.clone()).or_default().push(target.clone());
                by_pair.insert((source.clone(), target.clone()), pair);
            }
        }
    }
    for targets in graph.values_mut() {
        targets.sort();
    }
    PartitionedEdges {
        graph,
        by_pair,
        ancestor_pairs,
        same_directory,
    }
}

fn reaches_any(starts: &FxHashSet<String>, goals: &FxHashSet<String>, outgoing: &SameDirectory) -> bool {
    let mut seen = FxHashSet::default();
    let mut pending: Vec<String> = starts.iter().cloned().collect();
    while let Some(current) = pending.pop() {
        if !seen.insert(current.clone()) {
            continue;
        }
        let next = outgoing.get(&current);
        if next.is_some_and(|next| !next.is_disjoint(goals)) {
            return true;
        }
        if let Some(next) = next {
            pending.extend(next.difference(&seen).cloned());
        }
    }
    false
}

fn representative_edge<'a>(edges: &'a [ImportEdge], checked: &FxHashSet<String>) -> Option<&'a ImportEdge> {
    edges
        .iter()
        .filter(|edge| checked.contains(&edge.source))
        .min_by(|left, right| (&left.source, left.line, &left.target).cmp(&(&right.source, right.line, &right.target)))
}

fn trace_parents(parents: &FxHashMap<String, String>, node: &str, start: &str) -> Vec<String> {
    let mut path = vec![node.to_string()];
    while path.last().map(String::as_str) != Some(start) {
        let parent = parents
            .get(path.last().expect("path has a member"))
            .expect("breadth-first parent must exist")
            .clone();
        path.push(parent);
    }
    path.reverse();
    path
}

fn shortest_path(graph: &DependencyGraph, component: &FxHashSet<String>, start: &str, goal: &str) -> Vec<String> {
    let mut parents = FxHashMap::default();
    let mut queue = VecDeque::from([start.to_string()]);
    while let Some(node) = queue.pop_front() {
        if node == goal {
            return trace_parents(&parents, &node, start);
        }
        let fresh: Vec<String> = graph
            .get(&node)
            .into_iter()
            .flatten()
            .filter(|next| component.contains(*next) && next.as_str() != start && !parents.contains_key(*next))
            .cloned()
            .collect();
        for next in &fresh {
            parents.insert(next.clone(), node.clone());
        }
        queue.extend(fresh);
    }
    vec![start.to_string(), goal.to_string()]
}

fn cycle_message(cycle: &[String], witness: &ImportEdge) -> Finding {
    let chain = cycle.join(" -> ");
    Finding::code(
        witness.source.clone(),
        witness.line,
        CHECK_ID,
        Severity::Error,
        format!(
            "bidirectional directory dependency {chain} ({} imports {}); {DIRECTION_FIX}",
            witness.source, witness.target
        ),
    )
}

fn directory_cycle_finding(
    component: &FxHashSet<String>,
    graph: &DependencyGraph,
    by_pair: &PairEdges,
    checked: &FxHashSet<String>,
) -> Option<Finding> {
    let mut members: Vec<_> = component.iter().collect();
    members.sort();
    let first = members.into_iter().find_map(|source| {
        graph.get(source)?.iter().find_map(|target| {
            if !component.contains(target) {
                return None;
            }
            let pair = (source.clone(), target.clone());
            by_pair
                .get(&pair)
                .is_some_and(|edges| edges.iter().any(|edge| checked.contains(&edge.source)))
                .then_some(pair)
        })
    })?;
    let cycle = shortest_cycle(graph, component, &first.0);
    for index in 0..cycle.len().saturating_sub(1) {
        let pair = (cycle[index].clone(), cycle[index + 1].clone());
        if let Some(edge) = by_pair.get(&pair).and_then(|edges| representative_edge(edges, checked)) {
            let rotated = if index == 0 {
                cycle.clone()
            } else {
                cycle[index..cycle.len() - 1]
                    .iter()
                    .chain(&cycle[..index])
                    .chain(std::iter::once(&cycle[index]))
                    .cloned()
                    .collect()
            };
            return Some(cycle_message(&rotated, edge));
        }
    }
    let edge = by_pair
        .get(&first)
        .and_then(|edges| representative_edge(edges, checked))?;
    let mut path = vec![first.0.clone()];
    path.extend(shortest_path(graph, component, &first.1, &first.0));
    Some(cycle_message(&path, edge))
}

fn ancestor_pair_finding(
    parent_directory: &str,
    child_directory: &str,
    pairs: &PairEdges,
    same_directory: &SameDirectory,
    checked: &FxHashSet<String>,
) -> Option<Finding> {
    let down = pairs.get(&(parent_directory.to_string(), child_directory.to_string()))?;
    let up = pairs.get(&(child_directory.to_string(), parent_directory.to_string()))?;
    let parent_out: FxHashSet<String> = down.iter().map(|edge| edge.source.clone()).collect();
    let parent_in: FxHashSet<String> = up.iter().map(|edge| edge.target.clone()).collect();
    if parent_out.is_disjoint(&parent_in) && !reaches_any(&parent_in, &parent_out, same_directory) {
        return None;
    }
    let edges: Vec<_> = down.iter().chain(up).cloned().collect();
    let edge = representative_edge(&edges, checked)?;
    Some(Finding::code(
        edge.source.clone(),
        edge.line,
        CHECK_ID,
        Severity::Error,
        format!(
            "bidirectional parent-child directory dependency {parent_directory} <-> {child_directory} ({} imports {}); {DIRECTION_FIX}",
            edge.source, edge.target
        ),
    ))
}

fn detect_directory_direction(checked_paths: &[String], graph_paths: &[String]) -> Vec<Finding> {
    let mut barrels = FxHashSet::default();
    let mut directories = production_directories(checked_paths, &mut barrels);
    if directories.is_empty() {
        return Vec::new();
    }
    let checked: FxHashSet<String> = checked_paths.iter().cloned().collect();
    let checked_directories: FxHashSet<String> = directories.values().cloned().collect();
    let repository = repository_import_graph(graph_paths);
    let extra: Vec<String> = repository
        .sources
        .keys()
        .filter(|path| !checked.contains(*path))
        .cloned()
        .collect();
    directories.extend(production_directories(&extra, &mut barrels));
    let candidates: FxHashSet<String> = repository
        .sources
        .keys()
        .filter(|path| directories.contains_key(*path) && path.ends_with("__init__.py"))
        .cloned()
        .collect();
    let used: FxHashSet<String> = repository
        .edges
        .iter()
        .flat_map(|edge| [&edge.source, &edge.target])
        .filter(|path| candidates.contains(*path))
        .cloned()
        .collect();
    barrels.extend(
        used.into_iter()
            .filter(|path| repository.sources.get(path).is_some_and(is_pure_barrel_source)),
    );
    let partitioned = partition_edges(&repository.edges, &directories, &barrels);
    let mut components = cyclic_components(&partitioned.graph);
    components.sort_by_key(|component| component.iter().min().cloned());
    let mut findings: Vec<_> = components
        .iter()
        .filter(|component| !component.is_disjoint(&checked_directories))
        .filter_map(|component| directory_cycle_finding(component, &partitioned.graph, &partitioned.by_pair, &checked))
        .collect();
    let mut ancestor_keys: Vec<_> = partitioned.ancestor_pairs.keys().collect();
    ancestor_keys.sort();
    for (parent, child) in ancestor_keys {
        if !partitioned
            .ancestor_pairs
            .contains_key(&(child.clone(), parent.clone()))
            || !is_ancestor(parent, child)
            || (!checked_directories.contains(parent) && !checked_directories.contains(child))
        {
            continue;
        }
        if let Some(finding) = ancestor_pair_finding(
            parent,
            child,
            &partitioned.ancestor_pairs,
            &partitioned.same_directory,
            &checked,
        ) {
            findings.push(finding);
        }
    }
    findings
}

fn run_directory_direction(context: &PathCheckContext<'_>) -> Vec<Finding> {
    detect_directory_direction(context.files, context.graph_files.unwrap_or(context.files))
}

pub const CHECK: PathCheck = PathCheck {
    check_id: CHECK_ID,
    title: "Unidirectional Directory Imports",
    summary: "Mutual or cyclic import dependencies between non-ancestor directories and bidirectional parent-child directory coupling in Python, JS, and TS (excluding pure barrels and acyclic top-down layered flows). Catches cross-directory back-imports even when no single-file cycle exists. Tests are exempt.",
    run: run_directory_direction,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::composition::oop_and_imports::test_support::{TempDir, commit_all, init_repo, with_current_dir};

    fn write_fixture(temp: &TempDir, files: &[(&str, &str)]) -> Vec<String> {
        init_repo(temp.path());
        for (path, source) in files {
            temp.write(path, source);
        }
        commit_all(temp.path(), "fixture");
        files.iter().map(|(path, _)| (*path).to_string()).collect()
    }

    #[test]
    fn flags_bidirectional_directories_without_file_cycle() {
        let temp = TempDir::new("dep6-cross");
        let paths = write_fixture(
            &temp,
            &[
                ("pkg/__init__.py", ""),
                ("pkg/auth/__init__.py", ""),
                ("pkg/auth/service.py", "from pkg.billing.models import Invoice\n"),
                ("pkg/auth/models.py", "class User:\n    pass\n"),
                ("pkg/billing/__init__.py", ""),
                ("pkg/billing/service.py", "from pkg.auth.models import User\n"),
                ("pkg/billing/models.py", "class Invoice:\n    pass\n"),
            ],
        );
        let found = with_current_dir(temp.path(), || detect_directory_direction(&paths, &paths));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].severity, Severity::Error);
        assert!(found[0].message.starts_with("bidirectional directory dependency "));
    }

    #[test]
    fn allows_one_way_directory_dependencies() {
        let temp = TempDir::new("dep6-one-way");
        let paths = write_fixture(
            &temp,
            &[
                ("pkg/__init__.py", ""),
                ("pkg/api/__init__.py", ""),
                ("pkg/api/routes.py", "from pkg.services.orders import create_order\n"),
                ("pkg/services/__init__.py", ""),
                ("pkg/services/orders.py", "from pkg.domain.order import ORDER_ID\n"),
                ("pkg/domain/__init__.py", ""),
                ("pkg/domain/order.py", "ORDER_ID = 1\n"),
            ],
        );
        assert!(with_current_dir(temp.path(), || detect_directory_direction(&paths, &paths)).is_empty());
    }

    #[test]
    fn flags_parent_child_coupling() {
        let temp = TempDir::new("dep6-parent");
        let paths = write_fixture(
            &temp,
            &[
                ("pkg/__init__.py", ""),
                ("pkg/app.py", "from pkg.sub.a import A\n"),
                ("pkg/sub/__init__.py", ""),
                ("pkg/sub/a.py", "A = 1\n"),
                ("pkg/sub/b.py", "from pkg.app import run\n"),
            ],
        );
        let found = with_current_dir(temp.path(), || detect_directory_direction(&paths, &paths));
        assert_eq!(found.len(), 1);
        assert!(
            found[0]
                .message
                .starts_with("bidirectional parent-child directory dependency pkg <-> pkg/sub ")
        );
    }
}
