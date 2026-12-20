use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::cli::architecture::types::DependencyGraph;

pub fn condensed_layers(graph: &DependencyGraph) -> (Vec<Vec<String>>, Vec<Vec<String>>) {
    if graph.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let cycles = cyclic_components(graph);
    let scc_of = scc_mapping(graph, &cycles);
    let depths = layer_depths(&condensed_edges(graph, &scc_of));
    let mut by_depth: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    for directory in graph.keys() {
        by_depth
            .entry(depths[&scc_of[directory]])
            .or_default()
            .push(directory.clone());
    }
    (by_depth.into_values().collect(), cycles)
}

pub(crate) fn cyclic_components(graph: &DependencyGraph) -> Vec<Vec<String>> {
    let nodes = graph_nodes(graph);
    let reachable: BTreeMap<String, BTreeSet<String>> = nodes
        .iter()
        .map(|node| (node.clone(), reachable_from(graph, node)))
        .collect();
    let mut assigned = BTreeSet::new();
    let mut cycles = Vec::new();
    for node in &nodes {
        if assigned.contains(node) {
            continue;
        }
        let mut component: Vec<String> = nodes
            .iter()
            .filter(|other| reachable[*other].contains(node) && reachable[node].contains(*other))
            .cloned()
            .collect();
        component.sort();
        assigned.extend(component.iter().cloned());
        if component.len() > 1 {
            cycles.push(component);
        }
    }
    cycles.sort_by(|first, second| first[0].cmp(&second[0]));
    cycles
}

fn graph_nodes(graph: &DependencyGraph) -> BTreeSet<String> {
    graph.keys().cloned().chain(graph.values().flatten().cloned()).collect()
}

fn reachable_from(graph: &DependencyGraph, start: &str) -> BTreeSet<String> {
    let mut seen = BTreeSet::from([start.to_string()]);
    let mut queue = VecDeque::from([start.to_string()]);
    while let Some(node) = queue.pop_front() {
        let children = graph.get(&node).into_iter().flatten();
        let fresh: Vec<String> = children
            .filter(|child| seen.insert((*child).clone()))
            .cloned()
            .collect();
        queue.extend(fresh);
    }
    seen
}

fn scc_mapping(graph: &DependencyGraph, cycles: &[Vec<String>]) -> BTreeMap<String, String> {
    let mut scc_of: BTreeMap<String, String> = graph_nodes(graph)
        .into_iter()
        .map(|node| (node.clone(), node))
        .collect();
    for cycle in cycles {
        for node in cycle {
            scc_of.insert(node.clone(), cycle[0].clone());
        }
    }
    scc_of
}

fn condensed_edges(graph: &DependencyGraph, scc_of: &BTreeMap<String, String>) -> DependencyGraph {
    let mut edges: BTreeMap<String, BTreeSet<String>> = scc_of
        .values()
        .map(|representative| (representative.clone(), BTreeSet::new()))
        .collect();
    for (source, targets) in graph {
        let source_scc = &scc_of[source];
        let distinct = targets
            .iter()
            .map(|target| &scc_of[target])
            .filter(|target| *target != source_scc);
        for target_scc in distinct {
            edges
                .entry(source_scc.clone())
                .or_default()
                .insert((*target_scc).clone());
        }
    }
    edges
        .into_iter()
        .map(|(representative, children)| (representative, children.into_iter().collect()))
        .collect()
}

fn layer_depths(dag: &DependencyGraph) -> BTreeMap<String, usize> {
    let mut remaining: BTreeMap<String, usize> = dag.keys().map(|node| (node.clone(), 0)).collect();
    let mut depths: BTreeMap<String, usize> = dag.keys().map(|node| (node.clone(), 0)).collect();
    for children in dag.values() {
        for child in children {
            *remaining.entry(child.clone()).or_default() += 1;
        }
    }
    let mut queue: VecDeque<String> = dag.keys().filter(|node| remaining[*node] == 0).cloned().collect();
    while let Some(node) = queue.pop_front() {
        relax_children(dag, &node, &mut remaining, &mut depths, &mut queue);
    }
    depths
}

fn relax_children(
    dag: &DependencyGraph,
    node: &str,
    remaining: &mut BTreeMap<String, usize>,
    depths: &mut BTreeMap<String, usize>,
    queue: &mut VecDeque<String>,
) {
    let next_depth = depths[node] + 1;
    for child in &dag[node] {
        let depth = depths.entry(child.clone()).or_default();
        *depth = (*depth).max(next_depth);
        let remaining_child = remaining.entry(child.clone()).or_default();
        *remaining_child -= 1;
        if *remaining_child == 0 {
            queue.push_back(child.clone());
        }
    }
}
