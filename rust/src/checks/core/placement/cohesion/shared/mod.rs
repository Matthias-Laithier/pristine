mod script;

use std::hash::Hash;

use rustc_hash::{FxHashMap, FxHashSet};

pub(crate) use script::script_clusters;

pub(crate) const MIN_CLUSTER_SIZE: usize = 2;
pub(crate) type Graph = FxHashMap<String, FxHashSet<String>>;
pub(crate) type Set = FxHashSet<String>;

pub(crate) fn link_all(neighbors: &mut Graph, node: &str, targets: &Set) {
    neighbors
        .entry(node.to_string())
        .or_default()
        .extend(targets.iter().cloned());
    for target in targets {
        neighbors.entry(target.clone()).or_default().insert(node.to_string());
    }
}

fn enqueue<N: Clone + Eq + Hash>(candidate: N, visited: &mut FxHashSet<N>, pending: &mut Vec<N>) {
    if visited.insert(candidate.clone()) {
        pending.push(candidate);
    }
}

fn walk_component<N: Clone + Eq + Hash>(
    start: N,
    direct: &FxHashSet<N>,
    neighbors: &FxHashMap<N, FxHashSet<N>>,
) -> Vec<N> {
    let mut visited: FxHashSet<N> = [start.clone()].into_iter().collect();
    let mut pending = vec![start];
    let mut component = Vec::new();
    while let Some(node) = pending.pop() {
        if direct.contains(&node) {
            component.push(node.clone());
        }
        for candidate in neighbors.get(&node).into_iter().flatten() {
            enqueue(candidate.clone(), &mut visited, &mut pending);
        }
    }
    component
}

pub(crate) fn components<N: Clone + Eq + Hash + Ord>(
    direct: &FxHashSet<N>,
    neighbors: &FxHashMap<N, FxHashSet<N>>,
) -> Vec<Vec<N>> {
    let mut ordered: Vec<N> = direct.iter().cloned().collect();
    ordered.sort_unstable();
    let mut seen = FxHashSet::default();
    let mut clusters = Vec::new();
    for file in ordered {
        if seen.contains(&file) {
            continue;
        }
        let component = walk_component(file, direct, neighbors);
        seen.extend(component.iter().cloned());
        clusters.push(component);
    }
    clusters
}

pub(crate) fn connected_clusters(direct: &Set, neighbors: &Graph) -> Vec<Set> {
    components(direct, neighbors)
        .into_iter()
        .map(|component| component.into_iter().collect())
        .collect()
}

pub(crate) fn compact_clusters(public: &Set, neighbors: &Graph) -> String {
    let clusters = connected_clusters(public, neighbors);
    if clusters
        .iter()
        .any(|cluster| cluster.len() > public.len().saturating_sub(MIN_CLUSTER_SIZE))
    {
        return String::new();
    }
    clusters
        .iter()
        .map(|cluster| {
            let mut names: Vec<String> = cluster.iter().cloned().collect();
            names.sort_unstable();
            names.join(",")
        })
        .collect::<Vec<_>>()
        .join("|")
}

fn merge_group(mut merged: Vec<Set>, group: Set) -> Vec<Set> {
    let mut combined = group;
    let mut retained = Vec::new();
    for other in merged.drain(..) {
        if combined.is_disjoint(&other) {
            retained.push(other);
        } else {
            combined.extend(other);
        }
    }
    retained.push(combined);
    retained
}

pub(crate) fn disjoint_group_count(groups: impl IntoIterator<Item = Set>) -> usize {
    groups.into_iter().fold(Vec::new(), merge_group).len()
}

#[cfg(test)]
mod tests {
    use super::{Graph, Set, compact_clusters, disjoint_group_count, link_all};

    #[test]
    fn components_are_compacted_and_disjoint_consumers_are_merged() {
        let public: Set = ["a1", "a2", "b1", "b2"].map(str::to_string).into_iter().collect();
        let mut graph = Graph::default();
        link_all(&mut graph, "a1", &["a2".to_string()].into_iter().collect());
        link_all(&mut graph, "b1", &["b2".to_string()].into_iter().collect());
        assert_eq!(compact_clusters(&public, &graph), "a1,a2|b1,b2");
        let groups = vec![
            ["a".to_string()].into_iter().collect(),
            ["b".to_string()].into_iter().collect(),
            ["a".to_string(), "b".to_string()].into_iter().collect(),
        ];
        assert_eq!(disjoint_group_count(groups), 1);
    }
}
