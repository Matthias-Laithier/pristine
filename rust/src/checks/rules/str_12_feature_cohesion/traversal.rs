use rustc_hash::FxHashMap;

use super::graph::{Neighbors, Nodes, Outgoing};

fn enqueue_sub<'a>(
    candidate: &'a str,
    direct: &Nodes<'a>,
    sub_seen: &mut Nodes<'a>,
    pending: &mut Vec<&'a str>,
    prefix: &str,
) {
    if !direct.contains(candidate) && (prefix.is_empty() || candidate.starts_with(prefix)) && sub_seen.insert(candidate)
    {
        pending.push(candidate);
    }
}

fn bfs_sub<'a>(
    mut pending: Vec<&'a str>,
    direct: &Nodes<'a>,
    sub_seen: &mut Nodes<'a>,
    outgoing: &Outgoing<'a>,
    prefix: &str,
) {
    while let Some(node) = pending.pop() {
        for &candidate in outgoing.get(node).into_iter().flatten() {
            enqueue_sub(candidate, direct, sub_seen, &mut pending, prefix);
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

fn add_undirected<'a>(neighbors: &mut Neighbors<'a>, left: &'a str, right: &'a str) {
    neighbors.entry(left).or_default().insert(right);
    neighbors.entry(right).or_default().insert(left);
}

fn add_edges_into<'a>(
    node: &'a str,
    outgoing: &Outgoing<'a>,
    allowed: impl Fn(&str) -> bool,
    neighbors: &mut Neighbors<'a>,
) {
    for &target in outgoing.get(node).into_iter().flatten() {
        if allowed(target) {
            add_undirected(neighbors, node, target);
        }
    }
}

fn add_active_edges<'a>(
    active_sub: &Nodes<'a>,
    direct: &Nodes<'a>,
    outgoing: &Outgoing<'a>,
    neighbors: &mut Neighbors<'a>,
) {
    for &node in direct {
        add_edges_into(node, outgoing, |target| active_sub.contains(target), neighbors);
    }
    for &node in active_sub {
        add_edges_into(
            node,
            outgoing,
            |target| direct.contains(target) || active_sub.contains(target),
            neighbors,
        );
    }
}

fn add_file_neighbors<'a>(
    file: &'a str,
    direct: &Nodes<'a>,
    outgoing: &Outgoing<'a>,
    prefix: &str,
    neighbors: &mut Neighbors<'a>,
    sub_seen: &mut Nodes<'a>,
    pending: &mut Vec<&'a str>,
) {
    for &neighbor in outgoing.get(file).into_iter().flatten() {
        if direct.contains(neighbor) {
            add_undirected(neighbors, file, neighbor);
        } else if (prefix.is_empty() || neighbor.starts_with(prefix)) && sub_seen.insert(neighbor) {
            pending.push(neighbor);
        }
    }
}

fn direct_neighbors<'a>(
    files: &[&'a str],
    direct: &Nodes<'a>,
    outgoing: &Outgoing<'a>,
    prefix: &str,
) -> (Neighbors<'a>, Nodes<'a>, Vec<&'a str>) {
    let mut neighbors = Neighbors::default();
    let mut sub_seen = Nodes::default();
    let mut pending = Vec::new();
    for &file in files {
        add_file_neighbors(
            file,
            direct,
            outgoing,
            prefix,
            &mut neighbors,
            &mut sub_seen,
            &mut pending,
        );
    }
    (neighbors, sub_seen, pending)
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
    let (mut neighbors, mut sub_seen, pending) = direct_neighbors(files, direct, outgoing, &prefix);
    if pending.is_empty() {
        return neighbors;
    }
    bfs_sub(pending, direct, &mut sub_seen, outgoing, &prefix);
    let active_sub = reverse_sub(direct, &sub_seen, outgoing);
    if !active_sub.is_empty() {
        add_active_edges(&active_sub, direct, outgoing, &mut neighbors);
    }
    neighbors
}
