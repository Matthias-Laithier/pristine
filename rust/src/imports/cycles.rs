//! Dependency graph construction, strongly connected components, and shortest
//! import cycles. The SCC walk is an explicit-stack Tarjan, so deep repository
//! graphs cannot overflow the native stack.

use std::collections::VecDeque;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::imports::edges::ImportEdge;

pub type DependencyGraph = FxHashMap<String, Vec<String>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportCycle {
    pub path: Vec<String>,
    pub component_size: usize,
}

/// Build a sorted, self-edge-free dependency graph.
pub fn dependency_graph(edges: &[ImportEdge]) -> DependencyGraph {
    let mut targets: FxHashMap<&str, FxHashSet<&str>> = FxHashMap::default();
    for edge in edges {
        targets
            .entry(edge.source.as_str())
            .or_default()
            .insert(edge.target.as_str());
    }
    let mut graph = DependencyGraph::default();
    for (source, successors) in targets {
        let mut list: Vec<&str> = successors.into_iter().filter(|target| *target != source).collect();
        list.sort_unstable();
        graph.insert(source.to_string(), list.into_iter().map(str::to_string).collect());
    }
    graph
}

struct Frame<'a> {
    node: &'a str,
    successors: &'a [String],
    index: usize,
}

pub struct StronglyConnectedComponents<'a> {
    graph: &'a DependencyGraph,
    discovery_order: FxHashMap<&'a str, usize>,
    lowest_reachable: FxHashMap<&'a str, usize>,
    open_nodes: Vec<&'a str>,
    open_node_set: FxHashSet<&'a str>,
    pending: Vec<Frame<'a>>,
    components: Vec<Vec<&'a str>>,
}

impl<'a> StronglyConnectedComponents<'a> {
    pub fn new(graph: &'a DependencyGraph) -> Self {
        Self {
            graph,
            discovery_order: FxHashMap::default(),
            lowest_reachable: FxHashMap::default(),
            open_nodes: Vec::new(),
            open_node_set: FxHashSet::default(),
            pending: Vec::new(),
            components: Vec::new(),
        }
    }

    fn enter(&mut self, node: &'a str) {
        let order = self.discovery_order.len();
        self.discovery_order.insert(node, order);
        self.lowest_reachable.insert(node, order);
        self.open_nodes.push(node);
        self.open_node_set.insert(node);
        self.pending.push(Frame {
            node,
            successors: self.graph.get(node).map(Vec::as_slice).unwrap_or(&[]),
            index: 0,
        });
    }

    fn leave(&mut self, node: &'a str) {
        self.pending.pop();
        if let Some(parent) = self.pending.last() {
            let parent_low = self.lowest_reachable[parent.node];
            let node_low = self.lowest_reachable[node];
            if node_low < parent_low {
                self.lowest_reachable.insert(parent.node, node_low);
            }
        }
        if self.lowest_reachable[node] != self.discovery_order[node] {
            return;
        }
        let mut component = Vec::new();
        loop {
            let popped = self.open_nodes.pop().expect("SCC stack is non-empty");
            self.open_node_set.remove(popped);
            component.push(popped);
            if popped == node {
                break;
            }
        }
        self.components.push(component);
    }

    fn follow(&mut self, node: &'a str, successor: &'a str) {
        if !self.discovery_order.contains_key(successor) {
            self.enter(successor);
        } else if self.open_node_set.contains(successor) {
            let order = self.discovery_order[successor];
            if order < self.lowest_reachable[node] {
                self.lowest_reachable.insert(node, order);
            }
        }
    }

    fn explore(&mut self, start: &'a str) {
        self.enter(start);
        loop {
            let step = {
                let Some(frame) = self.pending.last_mut() else {
                    break;
                };
                if frame.index < frame.successors.len() {
                    let node = frame.node;
                    let successor = frame.successors[frame.index].as_str();
                    frame.index += 1;
                    Some((node, successor))
                } else {
                    None
                }
            };
            match step {
                Some((node, successor)) => self.follow(node, successor),
                None => {
                    let node = self.pending.last().expect("pending frame").node;
                    self.leave(node);
                }
            }
        }
    }

    pub fn find(&mut self) -> Vec<Vec<String>> {
        let mut nodes: Vec<&str> = self.graph.keys().map(String::as_str).collect();
        nodes.sort_unstable();
        for node in nodes {
            if !self.discovery_order.contains_key(node) {
                self.explore(node);
            }
        }
        std::mem::take(&mut self.components)
            .into_iter()
            .map(|component| component.into_iter().map(str::to_string).collect())
            .collect()
    }
}

fn trace_back(parents: &FxHashMap<&str, &str>, node: &str, start: &str) -> Vec<String> {
    let mut path: Vec<String> = vec![node.to_string()];
    while path.last().map(String::as_str) != Some(start) {
        let parent = parents
            .get(path.last().map(String::as_str).unwrap_or_default())
            .copied()
            .expect("breadth-first parent must exist on the path");
        path.push(parent.to_string());
    }
    path.reverse();
    path
}

/// Shortest cycle from `start` through the members of its component.
pub fn shortest_cycle(graph: &DependencyGraph, members: &FxHashSet<String>, start: &str) -> Vec<String> {
    let mut parents: FxHashMap<&str, &str> = FxHashMap::default();
    let mut queue: VecDeque<&str> = VecDeque::new();
    queue.push_back(start);
    while let Some(node) = queue.pop_front() {
        let successors = graph.get(node).map(Vec::as_slice).unwrap_or(&[]);
        if successors.iter().any(|successor| successor == start) {
            let mut path = trace_back(&parents, node, start);
            path.push(start.to_string());
            return path;
        }
        let mut fresh: Vec<&str> = Vec::new();
        for successor in successors {
            if members.contains(successor) && !parents.contains_key(successor.as_str()) && successor != start {
                fresh.push(successor);
            }
        }
        for successor in fresh {
            parents.insert(successor, node);
            queue.push_back(successor);
        }
    }
    Vec::new()
}

pub fn cyclic_components(graph: &DependencyGraph) -> Vec<FxHashSet<String>> {
    StronglyConnectedComponents::new(graph)
        .find()
        .into_iter()
        .filter(|component| component.len() > 1)
        .map(|component| component.into_iter().collect())
        .collect()
}

/// Cycles that include at least one checked file.
pub fn import_cycles(graph: &DependencyGraph, checked: &FxHashSet<String>) -> Vec<ImportCycle> {
    let mut cycles = Vec::new();
    for component in cyclic_components(graph) {
        let start = match component.iter().filter(|member| checked.contains(*member)).min() {
            Some(start) => start,
            None => continue,
        };
        let path = shortest_cycle(graph, &component, start);
        cycles.push(ImportCycle {
            path,
            component_size: component.len(),
        });
    }
    cycles
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imports::edges::ImportEdge;

    fn graph(edges: &[(&str, &str)]) -> DependencyGraph {
        let edges: Vec<ImportEdge> = edges
            .iter()
            .map(|(source, target)| ImportEdge::new(*source, *target, 1))
            .collect();
        dependency_graph(&edges)
    }

    #[test]
    fn dependency_graph_sorts_and_drops_self_edges() {
        let graph = graph(&[("b", "c"), ("a", "c"), ("a", "b"), ("a", "a")]);
        assert_eq!(graph["a"], vec!["b", "c"]);
        assert_eq!(graph["b"], vec!["c"]);
    }

    #[test]
    fn finds_strongly_connected_components() {
        let graph = graph(&[("a", "b"), ("b", "a"), ("c", "a"), ("d", "d")]);
        let components = cyclic_components(&graph);
        assert_eq!(components.len(), 1);
        assert_eq!(components[0].len(), 2);
        assert!(components[0].contains("a") && components[0].contains("b"));
    }

    #[test]
    fn reports_shortest_cycle_from_checked_member() {
        let graph = graph(&[("a", "b"), ("b", "c"), ("c", "a"), ("a", "c")]);
        let checked: FxHashSet<String> = ["b".to_string()].into_iter().collect();
        let cycles = import_cycles(&graph, &checked);
        assert_eq!(cycles.len(), 1);
        assert_eq!(cycles[0].component_size, 3);
        assert_eq!(cycles[0].path.first().map(String::as_str), Some("b"));
        assert_eq!(cycles[0].path.last().map(String::as_str), Some("b"));
        assert!(cycles[0].path.len() >= 3);
    }

    #[test]
    fn skips_components_without_checked_members() {
        let graph = graph(&[("a", "b"), ("b", "a")]);
        let checked: FxHashSet<String> = ["z".to_string()].into_iter().collect();
        assert!(import_cycles(&graph, &checked).is_empty());
    }

    #[test]
    fn handles_deep_chains_iteratively() {
        let mut edges = Vec::new();
        for index in 0..20_000 {
            edges.push(ImportEdge::new(format!("n{index}"), format!("n{}", index + 1), 1));
        }
        edges.push(ImportEdge::new("n20000", "n0", 1));
        let graph = dependency_graph(&edges);
        let components = cyclic_components(&graph);
        assert_eq!(components.len(), 1);
        assert_eq!(components[0].len(), 20_001);
    }
}
