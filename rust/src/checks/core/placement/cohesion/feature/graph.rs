use std::borrow::Cow;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::checks::core::placement::cohesion::shared::components;
use crate::checks::core::placement::common::{base_name, dir_of, directory_of, is_fast_test_name, normalized};
use crate::checks::core::placement::layout::directory_status;
use crate::imports::edges::{ImportEdge, SourceFile};

use super::{MIN_CLUSTER_SIZE, MIN_CLUSTERS};

pub(super) type Outgoing<'a> = FxHashMap<&'a str, Vec<&'a str>>;
pub(super) type Neighbors<'a> = FxHashMap<&'a str, FxHashSet<&'a str>>;
pub(super) type Nodes<'a> = FxHashSet<&'a str>;

pub(super) fn outgoing_graph<'a>(edges: &'a [ImportEdge], barrels: &Nodes<'a>) -> Outgoing<'a> {
    let mut outgoing = Outgoing::default();
    for edge in edges {
        if edge.source != edge.target
            && !barrels.contains(edge.source.as_str())
            && !barrels.contains(edge.target.as_str())
        {
            outgoing
                .entry(edge.source.as_str())
                .or_default()
                .push(edge.target.as_str());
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

fn is_candidate_file(normalized: &str) -> bool {
    if !directory_status(dir_of(normalized)).1 {
        return false;
    }
    let name = base_name(normalized);
    !name.ends_with(".d.ts") && !name.contains(".stories.") && !is_fast_test_name(name)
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
        if !is_candidate_file(&normalized) {
            continue;
        }
        by_dir.entry(directory_key(&normalized)).or_default().push(path);
    }
    let mut candidates: Vec<(Cow<'a, str>, Vec<&'a str>)> = by_dir
        .into_iter()
        .filter(|(_, files)| files.len() >= MIN_CLUSTER_SIZE * MIN_CLUSTERS)
        .filter(|(_, files)| files.iter().any(|path| checked.contains(*path)))
        .collect();
    candidates.sort_unstable_by(|(first, _), (second, _)| first.cmp(second));
    candidates
}
