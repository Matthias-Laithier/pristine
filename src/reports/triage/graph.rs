use std::cmp::Ordering;
use std::collections::BTreeMap;

use rustc_hash::{FxHashMap, FxHashSet};

use super::tarjan;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DependencyEdge {
    pub source: String,
    pub target: String,
}

#[derive(Debug, Clone)]
pub struct TriageSlice {
    pub path: String,
    pub start: usize,
    pub end: usize,
    pub fix_counts: BTreeMap<String, usize>,
    pub verify_counts: BTreeMap<String, usize>,
    pub errors: usize,
}

pub(super) struct ModuleGraph {
    ids: FxHashMap<String, usize>,
    adjacency: Vec<FxHashSet<usize>>,
    in_degree: Vec<usize>,
}

impl ModuleGraph {
    pub(super) fn build(paths: &[String], edges: &[DependencyEdge]) -> Self {
        let mut graph = Self {
            ids: paths
                .iter()
                .enumerate()
                .map(|(index, path)| (path.clone(), index))
                .collect(),
            adjacency: vec![FxHashSet::default(); paths.len()],
            in_degree: vec![0; paths.len()],
        };
        for edge in edges {
            graph.connect(edge);
        }
        graph
    }

    fn intern(&mut self, name: &str) -> usize {
        if let Some(&id) = self.ids.get(name) {
            return id;
        }
        let id = self.adjacency.len();
        self.ids.insert(name.to_string(), id);
        self.adjacency.push(FxHashSet::default());
        self.in_degree.push(0);
        id
    }

    fn connect(&mut self, edge: &DependencyEdge) {
        let source = self.intern(&edge.source);
        let target = self.intern(&edge.target);
        if source != target && self.adjacency[source].insert(target) {
            self.in_degree[target] += 1;
        }
    }

    pub(super) fn order(&self, slices: Vec<TriageSlice>) -> Vec<TriageSlice> {
        let ranks = tarjan::ranks(&self.adjacency);
        let mut indices: Vec<usize> = (0..slices.len()).collect();
        indices.sort_by(|&left, &right| self.compare(&slices, &ranks, left, right));
        indices.into_iter().map(|index| slices[index].clone()).collect()
    }

    fn compare(&self, slices: &[TriageSlice], ranks: &[i64], left: usize, right: usize) -> Ordering {
        ranks[left]
            .cmp(&ranks[right])
            .then_with(|| self.in_degree[right].cmp(&self.in_degree[left]))
            .then_with(|| slices[right].fix_counts.len().cmp(&slices[left].fix_counts.len()))
            .then_with(|| slices[left].path.cmp(&slices[right].path))
    }
}
