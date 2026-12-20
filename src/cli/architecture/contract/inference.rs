use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use crate::cli::architecture::graph::scoped_graph;
use crate::cli::architecture::layers::cyclic_components;
use crate::cli::architecture::paths::{is_inspected_dir, posix_parent, posix_parts};
use crate::cli::architecture::types::{ArchitectureBackend, DependencyGraph, ImportEdge};

pub const SERVICE_DIR_NAMES: &[&str] = &["services", "adapters", "clients", "integrations"];
pub const ISOLATED_CANDIDATES: &[&str] = &["src/features", "features", "src/modules", "modules"];
pub const EXCLUDE_CANDIDATES: &[&str] = &["generated", "dist", "build"];
pub const COMMON_LAYER_NAMES: &[&str] = &[
    "api",
    "routes",
    "routers",
    "web",
    "cli",
    "services",
    "application",
    "domain",
    "core",
    "models",
    "db",
    "infra",
    "storage",
];
const MIN_ISOLATED_SUBDIRS: usize = 2;
const MIN_LAYER_PATH: usize = 2;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InferredContract {
    pub exclude: Vec<String>,
    pub service_dirs: Vec<String>,
    pub layers: Vec<String>,
    pub isolated: Vec<String>,
}

pub fn infer_contract(target: &Path, backend: &dyn ArchitectureBackend) -> InferredContract {
    let excludes = detect_excludes(target);
    let scoped = scoped_graph(target, &excludes, backend);
    InferredContract {
        exclude: excludes,
        service_dirs: detect_service_dirs(target),
        layers: infer_layers(&scoped.prod_edges),
        isolated: detect_isolated(target),
    }
}

pub fn detect_service_dirs(target: &Path) -> Vec<String> {
    let mut found = BTreeSet::new();
    collect_service_dirs(target, &mut found);
    found.into_iter().collect()
}

pub fn detect_isolated(target: &Path) -> Vec<String> {
    ISOLATED_CANDIDATES
        .iter()
        .filter(|candidate| visible_subdir_count(&target.join(candidate)) >= MIN_ISOLATED_SUBDIRS)
        .map(|candidate| format!("{candidate}/*"))
        .collect()
}

pub fn detect_excludes(target: &Path) -> Vec<String> {
    EXCLUDE_CANDIDATES
        .iter()
        .filter(|name| target.join(name).is_dir())
        .map(|name| format!("{name}/**"))
        .collect()
}

fn collect_service_dirs(directory: &Path, found: &mut BTreeSet<String>) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let Some(name) = inspected_subdir(&entry) else {
            continue;
        };
        if SERVICE_DIR_NAMES.contains(&name.as_str()) {
            found.insert(name);
        }
        collect_service_dirs(&entry.path(), found);
    }
}

fn inspected_subdir(entry: &fs::DirEntry) -> Option<String> {
    if !entry.file_type().ok()?.is_dir() {
        return None;
    }
    let name = entry.file_name().to_string_lossy().into_owned();
    is_inspected_dir(&name).then_some(name)
}

fn visible_subdir_count(directory: &Path) -> usize {
    let Ok(entries) = fs::read_dir(directory) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|entry| inspected_subdir(entry).is_some())
        .count()
}

pub fn infer_layers(prod_edges: &[ImportEdge]) -> Vec<String> {
    let dag = layer_dag(prod_edges);
    if dag.is_empty() {
        return Vec::new();
    }
    let mut memo = BTreeMap::new();
    let mut nodes: Vec<&String> = dag.keys().collect();
    nodes.sort_by_key(|node| layer_rank(node));
    nodes
        .into_iter()
        .map(|node| best_layer_from(node, &dag, &mut memo))
        .min_by(|first, second| longer_then_ranked(first, second))
        .filter(|longest| longest.len() >= MIN_LAYER_PATH)
        .unwrap_or_default()
}

fn layer_rank(name: &str) -> usize {
    COMMON_LAYER_NAMES
        .iter()
        .position(|candidate| *candidate == name)
        .unwrap_or(COMMON_LAYER_NAMES.len())
}

fn layer_name_for_path(path: &str) -> Option<&'static str> {
    let parent = posix_parent(path);
    posix_parts(&parent)
        .into_iter()
        .rev()
        .find_map(|part| COMMON_LAYER_NAMES.iter().find(|name| **name == part).copied())
}

fn layer_dag(prod_edges: &[ImportEdge]) -> DependencyGraph {
    let mut raw: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut cache: BTreeMap<String, Option<&'static str>> = BTreeMap::new();
    for edge in prod_edges {
        let source_layer = *cache
            .entry(edge.source.clone())
            .or_insert_with(|| layer_name_for_path(&edge.source));
        let target_layer = *cache
            .entry(edge.target.clone())
            .or_insert_with(|| layer_name_for_path(&edge.target));
        if let (Some(source), Some(target)) = (source_layer, target_layer)
            && source != target
        {
            raw.entry(source.to_string()).or_default().insert(target.to_string());
            raw.entry(target.to_string()).or_default();
        }
    }
    without_cycles(raw)
}

fn without_cycles(raw: BTreeMap<String, BTreeSet<String>>) -> DependencyGraph {
    let graph: DependencyGraph = raw
        .into_iter()
        .map(|(node, children)| (node, children.into_iter().collect()))
        .collect();
    let cyclic_nodes: BTreeSet<String> = cyclic_components(&graph).into_iter().flatten().collect();
    graph
        .into_iter()
        .map(|(node, children)| (node, without_cyclic(children, &cyclic_nodes)))
        .collect()
}

fn without_cyclic(children: Vec<String>, cyclic_nodes: &BTreeSet<String>) -> Vec<String> {
    children
        .into_iter()
        .filter(|child| !cyclic_nodes.contains(child))
        .collect()
}

fn best_layer_from(node: &str, graph: &DependencyGraph, memo: &mut BTreeMap<String, Vec<String>>) -> Vec<String> {
    if let Some(cached) = memo.get(node) {
        return cached.clone();
    }
    let children = graph.get(node).cloned().unwrap_or_default();
    let best_tail = children
        .iter()
        .map(|child| best_layer_from(child, graph, memo))
        .min_by(|first, second| longer_then_ranked(first, second));
    let mut path = vec![node.to_string()];
    path.extend(best_tail.unwrap_or_default());
    memo.insert(node.to_string(), path.clone());
    path
}

fn longer_then_ranked(first: &[String], second: &[String]) -> std::cmp::Ordering {
    second
        .len()
        .cmp(&first.len())
        .then_with(|| layer_rank(&first[0]).cmp(&layer_rank(&second[0])))
}
