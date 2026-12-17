use std::collections::{BTreeMap, BTreeSet};

use crate::imports::edges::ImportEdge;

fn postorder(nodes: &BTreeSet<String>, outgoing: &BTreeMap<String, BTreeSet<String>>) -> Vec<String> {
    let mut visited = BTreeSet::new();
    let mut order = Vec::new();
    for start in nodes {
        if visited.contains(start) {
            continue;
        }
        let mut stack = vec![(start.clone(), false)];
        while let Some((node, done)) = stack.pop() {
            if done {
                order.push(node);
                continue;
            }
            if !visited.insert(node.clone()) {
                continue;
            }
            stack.push((node.clone(), true));
            if let Some(neighbors) = outgoing.get(&node) {
                for next in neighbors.iter().rev() {
                    if !visited.contains(next) {
                        stack.push((next.clone(), false));
                    }
                }
            }
        }
    }
    order
}

fn collect_component(
    root: &str,
    reverse: &BTreeMap<String, BTreeSet<String>>,
    assigned: &mut BTreeSet<String>,
) -> BTreeSet<String> {
    let mut component = BTreeSet::new();
    let mut pending = vec![root.to_string()];
    while let Some(current) = pending.pop() {
        if !assigned.insert(current.clone()) {
            continue;
        }
        component.insert(current.clone());
        if let Some(neighbors) = reverse.get(&current) {
            pending.extend(neighbors.iter().filter(|next| !assigned.contains(*next)).cloned());
        }
    }
    component
}

pub(super) fn dead_island_members(
    unreached: &BTreeSet<String>,
    edges: &[ImportEdge],
    prod_importers: &BTreeMap<String, BTreeSet<String>>,
) -> BTreeMap<String, String> {
    let mut outgoing: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut reverse: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for edge in edges {
        if edge.source != edge.target && unreached.contains(&edge.source) && unreached.contains(&edge.target) {
            outgoing
                .entry(edge.source.clone())
                .or_default()
                .insert(edge.target.clone());
            reverse
                .entry(edge.target.clone())
                .or_default()
                .insert(edge.source.clone());
        }
    }
    let mut assigned = BTreeSet::new();
    let mut islands = BTreeMap::new();
    for root in postorder(unreached, &outgoing).into_iter().rev() {
        if assigned.contains(&root) {
            continue;
        }
        let component = collect_component(&root, &reverse, &mut assigned);
        let closed = component.len() >= 2
            && component.iter().all(|node| {
                prod_importers
                    .get(node)
                    .is_none_or(|importers| importers.is_subset(&component))
            });
        if !closed {
            continue;
        }
        for node in &component {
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
    islands
}
