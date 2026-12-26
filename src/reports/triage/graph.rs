use std::cmp::Ordering;
use std::collections::BTreeMap;

use rustc_hash::FxHashMap;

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

pub(super) struct ModuleGraph<'a> {
    ids: FxHashMap<&'a str, usize>,
    adjacency: Vec<Vec<usize>>,
    in_degree: Vec<usize>,
}

impl<'a> ModuleGraph<'a> {
    pub(super) fn build(slices: &'a [TriageSlice], edges: &'a [DependencyEdge]) -> Self {
        let mut ids = FxHashMap::with_capacity_and_hasher(slices.len(), Default::default());
        for (index, slice) in slices.iter().enumerate() {
            ids.insert(slice.path.as_str(), index);
        }
        let mut graph = Self {
            ids,
            adjacency: vec![Vec::new(); slices.len()],
            in_degree: vec![0; slices.len()],
        };
        for edge in edges {
            graph.connect(edge);
        }
        graph.finalize_degrees();
        graph
    }

    fn intern(&mut self, name: &'a str) -> usize {
        if let Some(&id) = self.ids.get(name) {
            return id;
        }
        let id = self.adjacency.len();
        self.ids.insert(name, id);
        self.adjacency.push(Vec::new());
        self.in_degree.push(0);
        id
    }

    fn connect(&mut self, edge: &'a DependencyEdge) {
        let source = self.intern(edge.source.as_str());
        let target = self.intern(edge.target.as_str());
        if source != target {
            self.adjacency[source].push(target);
        }
    }

    fn finalize_degrees(&mut self) {
        for targets in &mut self.adjacency {
            if targets.len() > 1 {
                targets.sort_unstable();
                targets.dedup();
            }
            for &target in targets.iter() {
                self.in_degree[target] += 1;
            }
        }
    }

    pub(super) fn order_indices(&self, slices: &[TriageSlice]) -> Vec<usize> {
        let ranks = tarjan::ranks(&self.adjacency);
        let mut indices: Vec<usize> = (0..slices.len()).collect();
        indices.sort_by(|&left, &right| self.compare(slices, &ranks, left, right));
        indices
    }

    fn compare(&self, slices: &[TriageSlice], ranks: &[i64], left: usize, right: usize) -> Ordering {
        ranks[left]
            .cmp(&ranks[right])
            .then_with(|| self.in_degree[right].cmp(&self.in_degree[left]))
            .then_with(|| slices[right].fix_counts.len().cmp(&slices[left].fix_counts.len()))
            .then_with(|| slices[left].path.cmp(&slices[right].path))
    }
}
