use std::collections::VecDeque;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::imports::edges::ImportEdge;

pub type DependencyGraph = FxHashMap<String, Vec<String>>;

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

    fn pop_component(&mut self, node: &str) {
        let mut component = Vec::new();
        while let Some(popped) = self.open_nodes.pop() {
            self.open_node_set.remove(popped);
            component.push(popped);
            if popped == node {
                self.components.push(component);
                return;
            }
        }
    }

    fn leave(&mut self, node: &'a str) {
        self.pending.pop();
        if let Some(parent) = self.pending.last() {
            let low = self.lowest_reachable[node];
            let parent_node = parent.node;
            self.lowest_reachable
                .entry(parent_node)
                .and_modify(|value| *value = (*value).min(low));
        }
        if self.lowest_reachable[node] == self.discovery_order[node] {
            self.pop_component(node);
        }
    }

    fn visit_successor(&mut self, node: &'a str, successor: &'a str) {
        if !self.discovery_order.contains_key(successor) {
            self.enter(successor);
        } else if self.open_node_set.contains(successor) {
            let order = self.discovery_order[successor];
            self.lowest_reachable
                .entry(node)
                .and_modify(|value| *value = (*value).min(order));
        }
    }
    fn explore(&mut self, start: &'a str) {
        self.enter(start);
        while let Some(frame) = self.pending.last_mut() {
            if frame.index >= frame.successors.len() {
                let node = frame.node;
                self.leave(node);
                continue;
            }
            let node = frame.node;
            let successor = frame.successors[frame.index].as_str();
            frame.index += 1;
            self.visit_successor(node, successor);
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

fn cycle_path(parents: &FxHashMap<&str, &str>, node: &str, start: &str) -> Option<Vec<String>> {
    let mut path = vec![node.to_string()];
    while path.last().map(String::as_str) != Some(start) {
        let current = path.last()?;
        let parent = parents.get(current.as_str()).copied()?;
        path.push(parent.to_string());
    }
    path.reverse();
    path.push(start.to_string());
    Some(path)
}

pub fn shortest_cycle(graph: &DependencyGraph, members: &FxHashSet<String>, start: &str) -> Vec<String> {
    let returns_to_start = |successors: &[String]| successors.iter().any(|successor| successor == start);
    let mut parents: FxHashMap<&str, &str> = FxHashMap::default();
    let mut queue: VecDeque<&str> = VecDeque::new();
    queue.push_back(start);
    while let Some(node) = queue.pop_front() {
        let successors = graph.get(node).map(Vec::as_slice).unwrap_or(&[]);
        if returns_to_start(successors) {
            return cycle_path(&parents, node, start).unwrap_or_default();
        }
        let fresh: Vec<&str> = successors
            .iter()
            .map(String::as_str)
            .filter(|successor| {
                members.contains(*successor) && !parents.contains_key(*successor) && *successor != start
            })
            .collect();
        for successor in fresh {
            parents.insert(successor, node);
            queue.push_back(successor);
        }
    }
    Vec::new()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportCycle {
    pub path: Vec<String>,
    pub component_size: usize,
}

pub fn dependency_graph(edges: &[ImportEdge]) -> DependencyGraph {
    let mut targets: FxHashMap<&str, FxHashSet<&str>> = FxHashMap::default();
    for edge in edges {
        targets
            .entry(edge.source.as_str())
            .or_default()
            .insert(edge.target.as_str());
    }
    targets
        .into_iter()
        .map(|(source, successors)| {
            let mut list: Vec<&str> = successors.into_iter().filter(|target| *target != source).collect();
            list.sort_unstable();
            (source.to_string(), list.into_iter().map(str::to_string).collect())
        })
        .collect()
}

pub fn cyclic_components(graph: &DependencyGraph) -> Vec<FxHashSet<String>> {
    StronglyConnectedComponents::new(graph)
        .find()
        .into_iter()
        .filter(|component| component.len() > 1)
        .map(|component| component.into_iter().collect())
        .collect()
}

pub fn import_cycles(graph: &DependencyGraph, checked: &FxHashSet<String>) -> Vec<ImportCycle> {
    cyclic_components(graph)
        .into_iter()
        .filter_map(|component| {
            let start = component.iter().filter(|member| checked.contains(*member)).min()?;
            Some(ImportCycle {
                path: shortest_cycle(graph, &component, start),
                component_size: component.len(),
            })
        })
        .collect()
}
