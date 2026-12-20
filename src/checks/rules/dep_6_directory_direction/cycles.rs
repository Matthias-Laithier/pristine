use rustc_hash::{FxHashMap, FxHashSet};

use crate::files::paths::is_ancestor;
use crate::imports::cycles::{DependencyGraph, shortest_cycle};
use crate::imports::edges::ImportEdge;
use crate::reports::findings::{Finding, Severity};

pub(super) const CHECK_ID: &str = "DEP-6";
pub(super) const DIRECTION_FIX: &str = "keep imports flowing one way from broader modules to more specific ones; extract shared contracts into a lower-level directory or invert one dependency through an interface";

pub(super) type Directories = FxHashMap<String, String>;
pub(super) type PairEdges = FxHashMap<(String, String), Vec<ImportEdge>>;
pub(super) type SameDirectory = FxHashMap<String, FxHashSet<String>>;

#[derive(Default)]
pub(super) struct PartitionedEdges {
    pub(super) graph: DependencyGraph,
    pub(super) by_pair: PairEdges,
    pub(super) ancestor_pairs: PairEdges,
    pub(super) same_directory: SameDirectory,
}

pub(super) fn representative_edge<'a>(edges: &'a [ImportEdge], checked: &FxHashSet<String>) -> Option<&'a ImportEdge> {
    edges
        .iter()
        .filter(|edge| checked.contains(&edge.source))
        .min_by(|left, right| (&left.source, left.line, &left.target).cmp(&(&right.source, right.line, &right.target)))
}

fn direction_finding(witness: &ImportEdge, message: String) -> Finding {
    Finding::code(witness.source.clone(), witness.line, CHECK_ID, Severity::Error, message)
}

fn cycle_message(cycle: &[String], witness: &ImportEdge) -> Finding {
    let chain = cycle.join(" -> ");
    direction_finding(
        witness,
        format!(
            "bidirectional directory dependency {chain} ({} imports {}); {DIRECTION_FIX}",
            witness.source, witness.target
        ),
    )
}

fn checked_pair(
    component: &FxHashSet<String>,
    source: &str,
    target: &str,
    by_pair: &PairEdges,
    checked: &FxHashSet<String>,
) -> Option<(String, String)> {
    if !component.contains(target) {
        return None;
    }
    let pair = (source.to_string(), target.to_string());
    by_pair
        .get(&pair)
        .is_some_and(|edges| representative_edge(edges, checked).is_some())
        .then_some(pair)
}

fn first_checked_pair(
    component: &FxHashSet<String>,
    graph: &DependencyGraph,
    by_pair: &PairEdges,
    checked: &FxHashSet<String>,
) -> Option<(String, String)> {
    let mut members: Vec<_> = component.iter().collect();
    members.sort();
    members.into_iter().find_map(|source| {
        graph
            .get(source)?
            .iter()
            .find_map(|target| checked_pair(component, source, target, by_pair, checked))
    })
}

fn pair_edge<'a>(
    by_pair: &'a PairEdges,
    pair: &(String, String),
    checked: &FxHashSet<String>,
) -> Option<&'a ImportEdge> {
    by_pair.get(pair).and_then(|edges| representative_edge(edges, checked))
}

fn finding_on_cycle(cycle: &[String], by_pair: &PairEdges, checked: &FxHashSet<String>) -> Option<Finding> {
    for index in 0..cycle.len().saturating_sub(1) {
        let pair = (cycle[index].clone(), cycle[index + 1].clone());
        if let Some(edge) = pair_edge(by_pair, &pair, checked) {
            let rotated: Vec<String> = cycle[index..cycle.len() - 1]
                .iter()
                .chain(&cycle[..=index])
                .cloned()
                .collect();
            return Some(cycle_message(&rotated, edge));
        }
    }
    None
}

pub(super) fn directory_cycle_finding(
    component: &FxHashSet<String>,
    graph: &DependencyGraph,
    by_pair: &PairEdges,
    checked: &FxHashSet<String>,
) -> Option<Finding> {
    let first = first_checked_pair(component, graph, by_pair, checked)?;
    let cycle = shortest_cycle(graph, component, &first.0);
    if let Some(finding) = finding_on_cycle(&cycle, by_pair, checked) {
        return Some(finding);
    }
    let edge = pair_edge(by_pair, &first, checked)?;
    let mut forced = graph.clone();
    forced.insert(first.0.clone(), vec![first.1.clone()]);
    Some(cycle_message(&shortest_cycle(&forced, component, &first.0), edge))
}

fn reaches_any(starts: &FxHashSet<String>, goals: &FxHashSet<String>, outgoing: &SameDirectory) -> bool {
    let mut seen = FxHashSet::default();
    let mut pending: Vec<String> = starts.iter().cloned().collect();
    while let Some(current) = pending.pop() {
        if !seen.insert(current.clone()) {
            continue;
        }
        let Some(next) = outgoing.get(&current) else {
            continue;
        };
        if !next.is_disjoint(goals) {
            return true;
        }
        pending.extend(next.difference(&seen).cloned());
    }
    false
}

pub(super) fn ancestor_pair_finding(
    partitioned: &PartitionedEdges,
    parent_directory: &str,
    child_directory: &str,
    checked_directories: &FxHashSet<String>,
    checked: &FxHashSet<String>,
) -> Option<Finding> {
    if !is_ancestor(parent_directory, child_directory)
        || (!checked_directories.contains(parent_directory) && !checked_directories.contains(child_directory))
    {
        return None;
    }
    let pairs = &partitioned.ancestor_pairs;
    let down = pairs.get(&(parent_directory.to_string(), child_directory.to_string()))?;
    let up = pairs.get(&(child_directory.to_string(), parent_directory.to_string()))?;
    let parent_out: FxHashSet<String> = down.iter().map(|edge| edge.source.clone()).collect();
    let parent_in: FxHashSet<String> = up.iter().map(|edge| edge.target.clone()).collect();
    if parent_out.is_disjoint(&parent_in) && !reaches_any(&parent_in, &parent_out, &partitioned.same_directory) {
        return None;
    }
    let edges: Vec<_> = down.iter().chain(up).cloned().collect();
    let edge = representative_edge(&edges, checked)?;
    Some(direction_finding(
        edge,
        format!(
            "bidirectional parent-child directory dependency {parent_directory} <-> {child_directory} ({} imports {}); {DIRECTION_FIX}",
            edge.source, edge.target
        ),
    ))
}
