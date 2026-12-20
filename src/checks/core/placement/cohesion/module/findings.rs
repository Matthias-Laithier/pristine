use std::borrow::Cow;

use rustc_hash::FxHashMap;

use crate::checks::core::placement::cohesion::shared::{
    Graph, MIN_CLUSTER_SIZE, Set, connected_clusters, disjoint_group_count, link_all,
};
use crate::checks::core::placement::common::{base_name, dir_of, finding};
use crate::imports::edges::{ImportEdge, SourceFile};
use crate::reports::findings::{Finding, Severity};
use crate::reports::outcomes::CohesionFacts;

use super::symbols::{SymbolCache, cohesion_import_names};

const CHECK_ID: &str = "STR-19";
const ERROR_CLUSTERS: usize = 3;

pub(crate) type Facts<'a> = Cow<'a, CohesionFacts>;
type Roots<'a> = FxHashMap<&'a str, String>;

fn within_directory(path: &str, directory: &str) -> bool {
    path == directory
        || directory.is_empty()
        || directory == "/"
        || path.strip_prefix(directory).is_some_and(|rest| rest.starts_with('/'))
}

fn local_rust_edge(edge: &ImportEdge) -> bool {
    if !edge.source.ends_with(".rs") || !edge.target.ends_with(".rs") {
        return false;
    }
    let source = dir_of(&edge.source);
    let target = dir_of(&edge.target);
    within_directory(source, target) || within_directory(target, source)
}

fn decoded_graph(encoded: &str) -> (Set, Graph) {
    let clusters: Vec<Vec<String>> = encoded
        .split('|')
        .map(|part| part.split(',').map(str::to_string).collect())
        .collect();
    let by_name = clusters.iter().flatten().cloned().collect();
    let mut connected = Graph::default();
    for cluster in &clusters {
        let Some(first) = cluster.first() else {
            continue;
        };
        for name in cluster {
            connected.entry(name.clone()).or_default().insert(first.clone());
        }
        connected
            .entry(first.clone())
            .or_default()
            .extend(cluster.iter().cloned());
    }
    (by_name, connected)
}

fn group_consumers(group: &Set, consumers: &Graph) -> Option<Set> {
    if group.len() < MIN_CLUSTER_SIZE {
        return None;
    }
    let mut used = Set::default();
    for name in group {
        if let Some(directories) = consumers.get(name) {
            used.extend(directories.iter().cloned());
        }
    }
    (!used.is_empty()).then_some(used)
}

fn edge_import_names(
    edge: &ImportEdge,
    path: &str,
    sources: &FxHashMap<String, SourceFile>,
    facts: &FxHashMap<&str, Facts<'_>>,
    symbols: &mut SymbolCache,
    by_name: &Set,
    stem: &str,
) -> Option<Vec<String>> {
    let source = sources.get(edge.source.as_str())?;
    if path.ends_with(".py") {
        symbols.python_names(source, edge.line, by_name, stem)
    } else if let Some(file_facts) = facts.get(edge.source.as_str()) {
        cohesion_import_names(&file_facts.1, edge.line, by_name)
    } else {
        symbols.script_names(source, edge.line, by_name)
    }
}

fn link_import<'a>(
    edge: &'a ImportEdge,
    names: &[String],
    dirs: &FxHashMap<&str, &str>,
    roots: &mut Roots<'a>,
    connected: &mut Graph,
    consumers: &mut Graph,
    count_consumer: bool,
) {
    if names.is_empty() {
        return;
    }
    let first = roots
        .entry(edge.source.as_str())
        .or_insert_with(|| names[0].clone())
        .clone();
    let targets: Set = names
        .iter()
        .filter(|name| name.as_str() != first.as_str())
        .cloned()
        .collect();
    link_all(connected, &first, &targets);
    if count_consumer && let Some(directory) = dirs.get(edge.source.as_str()) {
        consumers.entry(first).or_default().insert((*directory).to_string());
    }
}

fn link_edge<'a>(
    edge: &'a ImportEdge,
    path: &str,
    names: &[String],
    dirs: &FxHashMap<&str, &str>,
    roots: &mut Roots<'a>,
    connected: &mut Graph,
    consumers: &mut Graph,
) {
    let count_consumer = !path.ends_with(".rs") || !local_rust_edge(edge);
    link_import(edge, names, dirs, roots, connected, consumers, count_consumer);
}

fn cohesion_finding(path: &str, groups: usize) -> Option<Finding> {
    if groups < MIN_CLUSTER_SIZE {
        return None;
    }
    let severity = if groups >= ERROR_CLUSTERS {
        Severity::Error
    } else {
        Severity::Warning
    };
    Some(finding(
        path,
        1,
        CHECK_ID,
        severity,
        format!(
            "module '{path}' holds {groups} unrelated symbol groups used by disjoint directories; split into focused modules"
        ),
    ))
}

pub(crate) fn module_finding(
    path: &str,
    encoded: &str,
    incoming: &[&ImportEdge],
    sources: &FxHashMap<String, SourceFile>,
    facts: &FxHashMap<&str, Facts<'_>>,
    dirs: &FxHashMap<&str, &str>,
    symbols: &mut SymbolCache,
) -> Option<Finding> {
    let (by_name, mut connected) = decoded_graph(encoded);
    let mut roots = Roots::default();
    let mut consumers = Graph::default();
    let stem = base_name(path).strip_suffix(".py").unwrap_or(base_name(path));
    for edge in incoming {
        let names = edge_import_names(edge, path, sources, facts, symbols, &by_name, stem)?;
        link_edge(edge, path, &names, dirs, &mut roots, &mut connected, &mut consumers);
    }
    let groups = disjoint_group_count(
        connected_clusters(&by_name, &connected)
            .into_iter()
            .filter_map(|group| group_consumers(&group, &consumers)),
    );
    cohesion_finding(path, groups)
}
