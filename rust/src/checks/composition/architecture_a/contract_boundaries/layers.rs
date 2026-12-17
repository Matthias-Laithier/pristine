//! DEP-7 layer flow: direct and transitive one-way top-down imports.

use std::collections::VecDeque;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::contract::matches_glob;
use crate::files::path_roles::is_test_path;
use crate::files::paths::pure_posix_parts;
use crate::imports::edges::ImportEdge;
use crate::imports::paths::dirname;
use crate::reports::findings::{Finding, Severity};

pub const CHECK_ID: &str = "DEP-7";

type Violation = Option<(Vec<String>, usize)>;

fn matches_layer(path: &str, layer: &str, parts: &[&str]) -> bool {
    if layer.contains('/') || layer.contains('*') {
        return matches_glob(path, layer);
    }
    parts.contains(&layer)
}

pub fn layer_index(path: &str, layers: &[String]) -> Option<usize> {
    let parent = dirname(path);
    let target = if parent.is_empty() { "." } else { parent };
    let parts = pure_posix_parts(target);
    layers.iter().position(|layer| matches_layer(path, layer, &parts))
}

fn outgoing_non_test(edges: &[ImportEdge], test_nodes: &FxHashSet<&str>) -> FxHashMap<String, Vec<String>> {
    let mut outgoing: FxHashMap<String, FxHashSet<String>> = FxHashMap::default();
    for edge in edges {
        if test_nodes.contains(edge.source.as_str()) || test_nodes.contains(edge.target.as_str()) {
            continue;
        }
        outgoing
            .entry(edge.source.clone())
            .or_default()
            .insert(edge.target.clone());
    }
    outgoing
        .into_iter()
        .map(|(source, targets)| {
            let mut sorted: Vec<String> = targets.into_iter().collect();
            sorted.sort();
            (source, sorted)
        })
        .collect()
}

fn reconstruct_chain(parents: &FxHashMap<String, Option<String>>, end: &str) -> Vec<String> {
    let mut chain = Vec::new();
    let mut node = Some(end.to_string());
    while let Some(current) = node {
        chain.push(current.clone());
        node = parents.get(&current).cloned().flatten();
    }
    chain.reverse();
    chain
}

fn step_layer_bfs(
    current: &str,
    source_layer: usize,
    outgoing: &FxHashMap<String, Vec<String>>,
    node_layers: &FxHashMap<String, Option<usize>>,
    queue: &mut VecDeque<String>,
    parents: &mut FxHashMap<String, Option<String>>,
) -> Violation {
    let empty = Vec::new();
    for next in outgoing.get(current).unwrap_or(&empty) {
        if parents.contains_key(next) {
            continue;
        }
        parents.insert(next.clone(), Some(current.to_string()));
        let next_layer = node_layers.get(next).copied().flatten();
        match next_layer {
            Some(layer) if source_layer > layer => {
                return Some((reconstruct_chain(parents, next), layer));
            }
            Some(_) => {}
            None => queue.push_back(next.clone()),
        }
    }
    None
}

fn transitive_violation(
    start: &str,
    source_layer: usize,
    outgoing: &FxHashMap<String, Vec<String>>,
    node_layers: &FxHashMap<String, Option<usize>>,
    memo: &mut FxHashMap<(String, usize), Violation>,
) -> Violation {
    let key = (start.to_string(), source_layer);
    if let Some(cached) = memo.get(&key) {
        return cached.clone();
    }
    let mut queue: VecDeque<String> = VecDeque::new();
    queue.push_back(start.to_string());
    let mut parents: FxHashMap<String, Option<String>> = FxHashMap::default();
    parents.insert(start.to_string(), None);
    while let Some(current) = queue.pop_front() {
        if let Some(result) = step_layer_bfs(&current, source_layer, outgoing, node_layers, &mut queue, &mut parents) {
            memo.insert(key, Some(result.clone()));
            return Some(result);
        }
    }
    memo.insert(key, None);
    None
}

fn direct_layer_finding(
    edge: &ImportEdge,
    layers: &[String],
    source_layer: usize,
    target_layer: usize,
    flow: &str,
) -> Option<Finding> {
    if source_layer <= target_layer {
        return None;
    }
    Some(Finding::code(
        edge.source.clone(),
        edge.line,
        CHECK_ID,
        Severity::Error,
        format!(
            "layer '{}' imports broader layer '{}' ({}); keep imports flowing one way down ({flow})",
            layers[source_layer], layers[target_layer], edge.target
        ),
    ))
}

pub fn layer_findings(
    edges: &[ImportEdge],
    checked: &FxHashSet<String>,
    layers: &[String],
    rel_paths: &FxHashMap<String, String>,
) -> Vec<Finding> {
    if layers.is_empty() {
        return Vec::new();
    }
    let mut nodes: FxHashSet<&str> = FxHashSet::default();
    for edge in edges {
        nodes.insert(edge.source.as_str());
        nodes.insert(edge.target.as_str());
    }
    let test_nodes: FxHashSet<&str> = nodes.iter().copied().filter(|node| is_test_path(*node)).collect();
    let node_layers: FxHashMap<String, Option<usize>> = nodes
        .iter()
        .map(|node| {
            let relative = rel_paths.get(*node).map(String::as_str).unwrap_or(node);
            ((*node).to_string(), layer_index(relative, layers))
        })
        .collect();
    let outgoing = outgoing_non_test(edges, &test_nodes);
    let flow = layers.join(" -> ");
    let mut memo: FxHashMap<(String, usize), Violation> = FxHashMap::default();
    let mut findings = Vec::new();
    for edge in edges {
        if !checked.contains(edge.source.as_str())
            || test_nodes.contains(edge.source.as_str())
            || test_nodes.contains(edge.target.as_str())
        {
            continue;
        }
        let Some(source_layer) = node_layers.get(edge.source.as_str()).copied().flatten() else {
            continue;
        };
        if let Some(target_layer) = node_layers.get(edge.target.as_str()).copied().flatten() {
            if let Some(finding) = direct_layer_finding(edge, layers, source_layer, target_layer, &flow) {
                findings.push(finding);
            }
            continue;
        }
        let Some((chain, reached_layer)) =
            transitive_violation(edge.target.as_str(), source_layer, &outgoing, &node_layers, &mut memo)
        else {
            continue;
        };
        let mut chain_text = vec![edge.source.clone()];
        chain_text.extend(chain);
        findings.push(Finding::code(
            edge.source.clone(),
            edge.line,
            CHECK_ID,
            Severity::Error,
            format!(
                "layer '{}' transitively imports broader layer '{}' ({}); keep imports flowing one way down ({flow})",
                layers[source_layer],
                layers[reached_layer],
                chain_text.join(" -> ")
            ),
        ));
    }
    findings
}
