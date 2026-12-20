use std::borrow::Cow;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::checks::core::placement::cohesion::shared::components;
use crate::checks::core::placement::common::{base_name, directory_of, is_fast_test_name, normalized};
use crate::checks::core::placement::directory_status::directory_status;
use crate::imports::edges::{ImportEdge, SourceFile};

use super::{MIN_CLUSTER_SIZE, MIN_CLUSTERS};

pub(super) type Outgoing<'a> = FxHashMap<&'a str, Vec<&'a str>>;
pub(super) type Neighbors<'a> = FxHashMap<&'a str, FxHashSet<&'a str>>;
pub(super) type Nodes<'a> = FxHashSet<&'a str>;

pub(super) fn outgoing_graph<'a>(edges: &'a [ImportEdge], barrels: &Nodes<'a>) -> Outgoing<'a> {
    let mut outgoing = Outgoing::with_capacity_and_hasher(edges.len() / 4, Default::default());
    let has_barrels = !barrels.is_empty();
    for edge in edges {
        if edge.source == edge.target {
            continue;
        }
        let source = edge.source.as_str();
        let target = edge.target.as_str();
        if has_barrels && (barrels.contains(source) || barrels.contains(target)) {
            continue;
        }
        let targets = outgoing.entry(source).or_default();
        if targets.last() != Some(&target) {
            targets.push(target);
        }
    }
    outgoing
}

pub(super) fn clusters_of<'a>(direct: &Nodes<'a>, neighbors: &Neighbors<'a>) -> Vec<Vec<&'a str>> {
    components(direct, neighbors)
        .into_iter()
        .map(|mut component| {
            component.sort_unstable();
            component
        })
        .collect()
}

fn directory_key<'a>(normalized: &Cow<'a, str>) -> Cow<'a, str> {
    match normalized {
        Cow::Borrowed(text) => Cow::Borrowed(directory_of(text)),
        Cow::Owned(text) => Cow::Owned(directory_of(text).to_string()),
    }
}

fn is_candidate_filename(normalized: &str) -> bool {
    let name = base_name(normalized);
    !name.ends_with(".d.ts") && !name.contains(".stories.") && !is_fast_test_name(name)
}

pub(super) fn edge_inits(edges: &[ImportEdge]) -> Nodes<'_> {
    let mut inits = Nodes::default();
    for edge in edges {
        if base_name(&edge.source) == crate::imports::barrels::PACKAGE_INIT {
            inits.insert(edge.source.as_str());
        }
        if base_name(&edge.target) == crate::imports::barrels::PACKAGE_INIT {
            inits.insert(edge.target.as_str());
        }
    }
    inits
}

pub(super) fn dense_dirs<'a>(sources: &'a FxHashMap<String, SourceFile>) -> FxHashSet<Cow<'a, str>> {
    let mut counts: FxHashMap<Cow<'a, str>, usize> = FxHashMap::default();
    for path in sources.keys() {
        *counts.entry(directory_key(&normalized(path))).or_insert(0) += 1;
    }
    counts
        .into_iter()
        .filter(|(_, count)| *count >= MIN_CLUSTER_SIZE * MIN_CLUSTERS)
        .map(|(dir, _)| dir)
        .collect()
}

pub(super) fn dir_of_path(path: &str) -> Cow<'_, str> {
    directory_key(&normalized(path))
}

pub(super) fn candidate_dirs<'a>(
    sources: &'a FxHashMap<String, SourceFile>,
    barrels: &Nodes<'a>,
    checked: &Nodes<'_>,
) -> Vec<(Cow<'a, str>, Vec<&'a str>)> {
    let mut by_dir: FxHashMap<Cow<'a, str>, Vec<&'a str>> = FxHashMap::default();
    for path in sources.keys() {
        let path = path.as_str();
        if barrels.contains(path) {
            continue;
        }
        let normalized = normalized(path);
        if !is_candidate_filename(&normalized) {
            continue;
        }
        by_dir.entry(directory_key(&normalized)).or_default().push(path);
    }
    let mut candidates: Vec<(Cow<'a, str>, Vec<&'a str>)> = by_dir
        .into_iter()
        .filter(|(_, files)| files.len() >= MIN_CLUSTER_SIZE * MIN_CLUSTERS)
        .filter(|(directory, _)| directory_status(directory).1)
        .filter(|(_, files)| files.iter().any(|path| checked.contains(*path)))
        .collect();
    candidates.sort_unstable_by(|(first, _), (second, _)| first.cmp(second));
    candidates
}
