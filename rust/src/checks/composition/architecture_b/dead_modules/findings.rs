use std::collections::{BTreeMap, BTreeSet};

use rustc_hash::{FxHashMap, FxHashSet};

use super::super::common::is_test_str;
use super::{candidate_paths, is_python_init};
use crate::imports::barrels::is_pure_barrel_source;
use crate::imports::cycles::{DependencyGraph, cyclic_components};
use crate::imports::edges::{ImportEdge, SourceFile};
use crate::imports::rust_imports::is_rust_test_support;
use crate::reports::findings::{Finding, Severity};

const CHECK_ID: &str = "DEP-12";
const ZERO_MSG: &str =
    "unreachable production module with zero importers; remove dead code or wire it from an entrypoint";
const TEST_MSG: &str =
    "module is only imported by tests and unreachable from production entrypoints; remove dead code or wire it";
const ISLAND_MSG: &str =
    "module belongs to an unreachable dead import island ({}); remove dead code or wire it from an entrypoint";

fn target_importers<'a>(
    edges: &'a [ImportEdge],
    targets: &BTreeSet<&str>,
) -> (FxHashSet<&'a str>, BTreeMap<String, BTreeSet<String>>) {
    let mut has_any = FxHashSet::default();
    let mut production: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for edge in edges {
        if edge.source == edge.target || !targets.contains(edge.target.as_str()) {
            continue;
        }
        has_any.insert(edge.target.as_str());
        if !is_test_str(&edge.source) && !is_rust_test_support(&edge.source) {
            production
                .entry(edge.target.clone())
                .or_default()
                .insert(edge.source.clone());
        }
    }
    (has_any, production)
}

fn message_for(
    path: &str,
    islands: &BTreeMap<String, String>,
    production: &BTreeMap<String, BTreeSet<String>>,
    has_any: &FxHashSet<&str>,
) -> Option<String> {
    if let Some(peers) = islands.get(path) {
        return Some(ISLAND_MSG.replacen("{}", peers, 1));
    }
    if production.contains_key(path) {
        return None;
    }
    Some(if has_any.contains(path) {
        TEST_MSG.to_string()
    } else {
        ZERO_MSG.to_string()
    })
}

type Nodes = BTreeSet<String>;
type Importers = BTreeMap<String, Nodes>;

fn closed(component: &Nodes, prod_importers: &Importers) -> bool {
    component.len() >= 2
        && component.iter().all(|node| {
            prod_importers
                .get(node)
                .is_none_or(|importers| importers.is_subset(component))
        })
}

fn insert_component(component: &Nodes, islands: &mut BTreeMap<String, String>) {
    for node in component {
        let peers = component
            .iter()
            .filter(|peer| *peer != node)
            .take(3)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        islands.insert(node.clone(), peers);
    }
}

fn island_graph(unreached: &Nodes, edges: &[ImportEdge]) -> DependencyGraph {
    let mut graph: DependencyGraph = unreached.iter().map(|node| (node.clone(), Vec::new())).collect();
    for edge in edges {
        if edge.source != edge.target && unreached.contains(&edge.source) && unreached.contains(&edge.target) {
            graph.entry(edge.source.clone()).or_default().push(edge.target.clone());
        }
    }
    graph
}

fn dead_island_members(
    unreached: &Nodes,
    edges: &[ImportEdge],
    prod_importers: &Importers,
) -> BTreeMap<String, String> {
    let graph = island_graph(unreached, edges);
    let mut islands = BTreeMap::new();
    for members in cyclic_components(&graph) {
        let component: Nodes = members.into_iter().collect();
        if closed(&component, prod_importers) {
            insert_component(&component, &mut islands);
        }
    }
    islands
}

fn collect_findings(
    sources: &FxHashMap<String, SourceFile>,
    edges: &[ImportEdge],
    unreached: &BTreeSet<&str>,
    checked: &FxHashSet<&str>,
) -> Vec<Finding> {
    if unreached.is_empty() {
        return Vec::new();
    }
    let (has_any, production) = target_importers(edges, unreached);
    let islands = dead_island_members(
        &unreached.iter().map(|path| (*path).to_string()).collect(),
        edges,
        &production,
    );
    let mut findings = Vec::new();
    for path in unreached {
        let Some(source) = sources.get(*path).filter(|_| checked.contains(path)) else {
            continue;
        };
        if is_python_init(path) && is_pure_barrel_source(source) {
            continue;
        }
        let Some(message) = message_for(path, &islands, &production, &has_any) else {
            continue;
        };
        findings.push(Finding::code(*path, 1, CHECK_ID, Severity::Warning, message));
    }
    findings
}

pub(super) fn for_paths<'a>(
    paths: &'a [String],
    checked_paths: &'a [String],
    sources: &'a FxHashMap<String, SourceFile>,
    edges: &[ImportEdge],
    reachable: &FxHashSet<&'a str>,
) -> Vec<Finding> {
    let targets: FxHashSet<&str> = paths.iter().map(String::as_str).collect();
    let unreached = candidate_paths(&targets, reachable, sources);
    let checked: FxHashSet<&str> = checked_paths.iter().map(String::as_str).collect();
    collect_findings(sources, edges, &unreached, &checked)
}
