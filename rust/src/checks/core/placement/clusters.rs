use rustc_hash::{FxHashMap, FxHashSet};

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

fn walk_component(start: &str, neighbors: &Graph) -> Set {
    let mut component: Set = [start.to_string()].into_iter().collect();
    let mut pending = vec![start.to_string()];
    while let Some(node) = pending.pop() {
        let fresh: Vec<String> = neighbors
            .get(&node)
            .into_iter()
            .flat_map(|nodes| nodes.iter())
            .filter(|candidate| !component.contains(*candidate))
            .cloned()
            .collect();
        component.extend(fresh.iter().cloned());
        pending.extend(fresh);
    }
    component
}

pub(crate) fn connected_clusters(direct: &Set, neighbors: &Graph) -> Vec<Set> {
    let mut ordered: Vec<String> = direct.iter().cloned().collect();
    ordered.sort_unstable();
    let mut seen = Set::default();
    let mut clusters = Vec::new();
    for file in ordered {
        if seen.contains(&file) {
            continue;
        }
        let component: Set = if neighbors.contains_key(&file) {
            walk_component(&file, neighbors)
                .into_iter()
                .filter(|name| direct.contains(name))
                .collect()
        } else {
            [file.clone()].into_iter().collect()
        };
        seen.extend(component.iter().cloned());
        clusters.push(component);
    }
    clusters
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

pub(crate) fn disjoint_group_count(groups: impl IntoIterator<Item = Set>) -> usize {
    let mut merged: Vec<Set> = Vec::new();
    for group in groups {
        let mut combined = group;
        let mut retained = Vec::new();
        for other in merged {
            if combined.is_disjoint(&other) {
                retained.push(other);
            } else {
                combined.extend(other);
            }
        }
        retained.push(combined);
        merged = retained;
    }
    merged.len()
}

#[cfg(test)]
mod tests {
    use super::*;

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
