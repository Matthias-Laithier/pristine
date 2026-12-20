use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;

use crate::cli::architecture::paths::{path_text, posix_parent, posix_parts, realpath};
use crate::contract::{Contract, ContractError, cwd_exclude_patterns, load_contract};
use crate::files::path_roles::is_test_path;

pub use crate::cli::architecture::layers::condensed_layers;
pub use crate::cli::architecture::paths::{scope_relative, workspace_root};
pub use crate::cli::architecture::types::{
    ArchitectureBackend, DependencyGraph, EXIT_CLEAN, EXIT_THRESHOLD_EXCEEDED, EXIT_UNRESOLVED, EXIT_USAGE, ImportEdge,
    ImportGraph, ScopedGraph,
};

pub fn load_safe_contract(anchor: &Path) -> Result<Contract, ContractError> {
    load_contract(Some(anchor))
}

pub fn contract_exclude_patterns(contract: Option<&Contract>) -> Vec<String> {
    contract.map_or_else(Vec::new, |contract| {
        cwd_exclude_patterns(&contract.exclude, contract.root_dir.as_deref())
    })
}

pub fn reverse_adjacency(edges: &[ImportEdge]) -> BTreeMap<String, BTreeSet<String>> {
    let mut reverse: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for edge in edges.iter().filter(|edge| edge.source != edge.target) {
        reverse
            .entry(edge.target.clone())
            .or_default()
            .insert(edge.source.clone());
    }
    reverse
}

pub fn reverse_closure(touched: &[String], reverse: &BTreeMap<String, BTreeSet<String>>) -> BTreeSet<String> {
    let mut visited: BTreeSet<String> = touched.iter().cloned().collect();
    let mut queue: VecDeque<String> = touched.iter().cloned().collect();
    while let Some(current) = queue.pop_front() {
        let importers = reverse.get(&current).into_iter().flatten();
        queue.extend(
            importers
                .filter(|importer| visited.insert((*importer).clone()))
                .cloned(),
        );
    }
    visited
}

pub fn scoped_graph(target: &Path, excludes: &[String], backend: &dyn ArchitectureBackend) -> ScopedGraph {
    let discovered = backend.discover_files(&[target.to_path_buf()], excludes);
    if discovered.is_empty() {
        return ScopedGraph::default();
    }
    let graph = backend.import_graph(&discovered);
    let scope: BTreeSet<String> = discovered.into_iter().collect();
    let root = path_text(&realpath(target));
    let relative: BTreeMap<String, String> = graph
        .sources
        .iter()
        .filter(|path| scope.contains(*path))
        .map(|path| (path.clone(), scope_relative(path, &root)))
        .collect();
    let (prod_files, test_files) = split_scoped_files(&relative);
    ScopedGraph {
        prod_edges: scoped_edges(&graph.edges, &relative, &prod_files),
        prod_files,
        test_files,
    }
}

fn split_scoped_files(relative: &BTreeMap<String, String>) -> (Vec<String>, Vec<String>) {
    let mut prod_files: Vec<String> = relative.values().filter(|path| !is_test_path(path)).cloned().collect();
    let mut test_files: Vec<String> = relative.values().filter(|path| is_test_path(path)).cloned().collect();
    prod_files.sort();
    test_files.sort();
    (prod_files, test_files)
}

fn scoped_edges(edges: &[ImportEdge], relative: &BTreeMap<String, String>, prod_files: &[String]) -> Vec<ImportEdge> {
    let prod: BTreeSet<&str> = prod_files.iter().map(String::as_str).collect();
    edges
        .iter()
        .filter_map(|edge| {
            let source = relative.get(&edge.source)?;
            let target = relative.get(&edge.target)?;
            let internal = source != target && prod.contains(source.as_str()) && prod.contains(target.as_str());
            internal.then(|| ImportEdge::new(source, target, edge.line))
        })
        .collect()
}

pub fn is_ancestor_dir(first: &str, second: &str) -> bool {
    let first_parts = posix_parts(first);
    let second_parts = posix_parts(second);
    first_parts.len() < second_parts.len() && second_parts.starts_with(&first_parts)
}

pub fn directory_graph(prod_files: &[String], prod_edges: &[ImportEdge]) -> DependencyGraph {
    let parent_of: BTreeMap<&str, String> = prod_files
        .iter()
        .map(|path| (path.as_str(), posix_parent(path)))
        .collect();
    let mut targets: BTreeMap<String, BTreeSet<String>> = parent_of
        .values()
        .map(|directory| (directory.clone(), BTreeSet::new()))
        .collect();
    let mut seen_pairs = BTreeSet::new();
    for edge in prod_edges {
        let source_dir = directory_of(&parent_of, &edge.source);
        let target_dir = directory_of(&parent_of, &edge.target);
        let pair = (source_dir.clone(), target_dir.clone());
        let nested = is_ancestor_dir(&source_dir, &target_dir) || is_ancestor_dir(&target_dir, &source_dir);
        if source_dir != target_dir && seen_pairs.insert(pair) && !nested {
            targets.entry(source_dir).or_default().insert(target_dir.clone());
            targets.entry(target_dir).or_default();
        }
    }
    targets
        .into_iter()
        .map(|(directory, children)| (directory, children.into_iter().collect()))
        .collect()
}

fn directory_of(parent_of: &BTreeMap<&str, String>, path: &str) -> String {
    parent_of.get(path).cloned().unwrap_or_else(|| posix_parent(path))
}
