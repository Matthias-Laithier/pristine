use super::shared::{CHECK_ID, RelPaths, Violation, graph_nodes, outgoing_non_test, step_layer_bfs};
use crate::contract::matches_glob;
use crate::files::path_roles::is_test_path;
use crate::files::paths::pure_posix_parts;
use crate::imports::edges::ImportEdge;
use crate::imports::paths::dirname;
use crate::reports::findings::{Finding, Severity};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::VecDeque;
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
fn layer_error(edge: &ImportEdge, message: String) -> Finding {
    Finding::code(edge.source.clone(), edge.line, CHECK_ID, Severity::Error, message)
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
    Some(layer_error(
        edge,
        format!(
            "layer '{}' imports broader layer '{}' ({}); keep imports flowing one way down ({flow})",
            layers[source_layer], layers[target_layer], edge.target
        ),
    ))
}
fn node_layers(nodes: &FxHashSet<&str>, layers: &[String], rel_paths: &RelPaths) -> FxHashMap<String, Option<usize>> {
    nodes
        .iter()
        .map(|node| {
            let relative = rel_paths.get(*node).map(String::as_str).unwrap_or(node);
            ((*node).to_string(), layer_index(relative, layers))
        })
        .collect()
}
fn transitive_layer_finding(
    edge: &ImportEdge,
    layers: &[String],
    flow: &str,
    source_layer: usize,
    chain: Vec<String>,
    reached_layer: usize,
) -> Finding {
    let chain_text = std::iter::once(edge.source.as_str())
        .chain(chain.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join(" -> ");
    layer_error(
        edge,
        format!(
            "layer '{}' transitively imports broader layer '{}' ({}); keep imports flowing one way down ({flow})",
            layers[source_layer], layers[reached_layer], chain_text
        ),
    )
}
struct LayerLookup<'a> {
    layers: &'a [String],
    flow: &'a str,
    checked: &'a FxHashSet<String>,
    test_nodes: &'a FxHashSet<&'a str>,
    node_layers: FxHashMap<String, Option<usize>>,
    outgoing: FxHashMap<String, Vec<String>>,
}
fn is_candidate_edge(edge: &ImportEdge, lookup: &LayerLookup<'_>) -> bool {
    lookup.checked.contains(edge.source.as_str())
        && !lookup.test_nodes.contains(edge.source.as_str())
        && !lookup.test_nodes.contains(edge.target.as_str())
}
fn layer_finding(
    edge: &ImportEdge,
    lookup: &LayerLookup<'_>,
    memo: &mut FxHashMap<(String, usize), Violation>,
) -> Option<Finding> {
    if !is_candidate_edge(edge, lookup) {
        return None;
    }
    let source_layer = lookup.node_layers.get(edge.source.as_str()).copied().flatten()?;
    if let Some(target_layer) = lookup.node_layers.get(edge.target.as_str()).copied().flatten() {
        return direct_layer_finding(edge, lookup.layers, source_layer, target_layer, lookup.flow);
    }
    let (chain, reached_layer) = transitive_violation(
        edge.target.as_str(),
        source_layer,
        &lookup.outgoing,
        &lookup.node_layers,
        memo,
    )?;
    Some(transitive_layer_finding(
        edge,
        lookup.layers,
        lookup.flow,
        source_layer,
        chain,
        reached_layer,
    ))
}
pub fn layer_findings(
    edges: &[ImportEdge],
    checked: &FxHashSet<String>,
    layers: &[String],
    rel_paths: &RelPaths,
) -> Vec<Finding> {
    if layers.is_empty() {
        return Vec::new();
    }
    let nodes = graph_nodes(edges);
    let test_nodes: FxHashSet<&str> = nodes.iter().copied().filter(|node| is_test_path(*node)).collect();
    let flow = layers.join(" -> ");
    let lookup = LayerLookup {
        layers,
        flow: &flow,
        checked,
        test_nodes: &test_nodes,
        node_layers: node_layers(&nodes, layers, rel_paths),
        outgoing: outgoing_non_test(edges, &test_nodes),
    };
    let mut memo: FxHashMap<(String, usize), Violation> = FxHashMap::default();
    edges
        .iter()
        .filter_map(|edge| layer_finding(edge, &lookup, &mut memo))
        .collect()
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
    let result = loop {
        let Some(current) = queue.pop_front() else {
            break None;
        };
        if let Some(result) = step_layer_bfs(&current, source_layer, outgoing, node_layers, &mut queue, &mut parents) {
            break Some(result);
        }
    };
    memo.insert(key, result.clone());
    result
}
