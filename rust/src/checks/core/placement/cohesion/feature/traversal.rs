use rustc_hash::FxHashMap;

use super::graph::{Neighbors, Nodes, Outgoing};

fn enqueue<'a>(candidate: &'a str, seen: &mut Nodes<'a>, pending: &mut Vec<&'a str>, prefix: &str) {
    if seen.contains(candidate) || (!prefix.is_empty() && !candidate.starts_with(prefix)) {
        return;
    }
    seen.insert(candidate);
    pending.push(candidate);
}

pub(super) fn bfs_from<'a>(starts: &[&'a str], seen: &mut Nodes<'a>, outgoing: &Outgoing<'a>, prefix: &str) {
    let mut pending = starts.to_vec();
    while let Some(node) = pending.pop() {
        for &candidate in outgoing.get(node).into_iter().flatten() {
            enqueue(candidate, seen, &mut pending, prefix);
        }
    }
}

fn has_direct_parent(node: &str, direct: &Nodes<'_>, outgoing: &Outgoing<'_>) -> bool {
    outgoing
        .get(node)
        .is_some_and(|neighbors| neighbors.iter().any(|neighbor| direct.contains(*neighbor)))
}

fn direct_parents<'a>(direct: &Nodes<'a>, sub_seen: &Nodes<'a>, outgoing: &Outgoing<'a>) -> Vec<&'a str> {
    sub_seen
        .iter()
        .copied()
        .filter(|node| has_direct_parent(node, direct, outgoing))
        .collect()
}

fn add_local_edges<'a>(
    source: &'a str,
    sub_seen: &Nodes<'a>,
    outgoing: &Outgoing<'a>,
    local_in: &mut FxHashMap<&'a str, Vec<&'a str>>,
) {
    for target in outgoing.get(source).into_iter().flatten() {
        if sub_seen.contains(*target) {
            local_in.entry(*target).or_default().push(source);
        }
    }
}

fn local_incoming<'a>(sub_seen: &Nodes<'a>, outgoing: &Outgoing<'a>) -> FxHashMap<&'a str, Vec<&'a str>> {
    let mut local_in = FxHashMap::default();
    for source in sub_seen {
        add_local_edges(source, sub_seen, outgoing, &mut local_in);
    }
    local_in
}

fn enqueue_reverse<'a>(candidate: &'a str, seen: &mut Nodes<'a>, pending: &mut Vec<&'a str>) {
    if seen.insert(candidate) {
        pending.push(candidate);
    }
}

fn walk_reverse<'a>(back: Vec<&'a str>, local_in: &FxHashMap<&'a str, Vec<&'a str>>) -> Nodes<'a> {
    let mut seen: Nodes<'a> = back.iter().copied().collect();
    let mut pending = back;
    while let Some(node) = pending.pop() {
        for &candidate in local_in.get(node).into_iter().flatten() {
            enqueue_reverse(candidate, &mut seen, &mut pending);
        }
    }
    seen
}

pub(super) fn reverse_sub<'a>(direct: &Nodes<'a>, sub_seen: &Nodes<'a>, outgoing: &Outgoing<'a>) -> Nodes<'a> {
    let back = direct_parents(direct, sub_seen, outgoing);
    if back.is_empty() {
        return Nodes::default();
    }
    let local_in = local_incoming(sub_seen, outgoing);
    walk_reverse(back, &local_in)
}

fn add_active_edge<'a>(
    node: &'a str,
    target: &'a str,
    active: &Nodes<'a>,
    direct: &Nodes<'a>,
    neighbors: &mut Neighbors<'a>,
) {
    if !active.contains(target) || (direct.contains(node) && direct.contains(target)) {
        return;
    }
    neighbors.entry(node).or_default().insert(target);
    neighbors.entry(target).or_default().insert(node);
}

pub(super) fn add_active_edges<'a>(
    active: &Nodes<'a>,
    direct: &Nodes<'a>,
    outgoing: &Outgoing<'a>,
    neighbors: &mut Neighbors<'a>,
) {
    for node in active {
        for &target in outgoing.get(*node).into_iter().flatten() {
            add_active_edge(node, target, active, direct, neighbors);
        }
    }
}

fn add_file_neighbors<'a>(
    file: &'a str,
    direct: &Nodes<'a>,
    outgoing: &Outgoing<'a>,
    prefix: &str,
    neighbors: &mut Neighbors<'a>,
    sub_starts: &mut Vec<&'a str>,
) {
    for &neighbor in outgoing.get(file).into_iter().flatten() {
        if direct.contains(neighbor) {
            neighbors.entry(file).or_default().insert(neighbor);
            neighbors.entry(neighbor).or_default().insert(file);
        } else if prefix.is_empty() || neighbor.starts_with(prefix) {
            sub_starts.push(neighbor);
        }
    }
}

fn direct_neighbors<'a>(
    files: &[&'a str],
    direct: &Nodes<'a>,
    outgoing: &Outgoing<'a>,
    prefix: &str,
) -> (Neighbors<'a>, Vec<&'a str>) {
    let mut neighbors = Neighbors::default();
    let mut sub_starts = Vec::new();
    for file in files {
        add_file_neighbors(file, direct, outgoing, prefix, &mut neighbors, &mut sub_starts);
    }
    (neighbors, sub_starts)
}

pub(super) fn active_neighbors<'a>(
    files: &[&'a str],
    direct: &Nodes<'a>,
    outgoing: &Outgoing<'a>,
    directory: &str,
) -> Neighbors<'a> {
    let prefix = if directory == "." {
        String::new()
    } else {
        format!("{directory}/")
    };
    let (mut neighbors, sub_starts) = direct_neighbors(files, direct, outgoing, &prefix);
    if sub_starts.is_empty() {
        return neighbors;
    }
    let starts: Nodes<'a> = sub_starts.iter().copied().collect();
    let mut out_seen: Nodes<'a> = direct.union(&starts).copied().collect();
    bfs_from(&sub_starts, &mut out_seen, outgoing, &prefix);
    let sub_seen: Nodes<'a> = out_seen.difference(direct).copied().collect();
    let active_sub = reverse_sub(direct, &sub_seen, outgoing);
    if !active_sub.is_empty() {
        let active: Nodes<'a> = direct.union(&active_sub).copied().collect();
        add_active_edges(&active, direct, outgoing, &mut neighbors);
    }
    neighbors
}
