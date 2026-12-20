mod graph;
#[cfg(test)]
mod tests;
mod traversal;

use rayon::prelude::*;
use rustc_hash::FxHashMap;

use crate::checks::core::placement::common::{base_name, finding};
use crate::checks::definitions::{Fact, FindingScope, PathCheck, PathCheckContext};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::imports::barrels::{PACKAGE_INIT, SCRIPT_INDEX_NAMES, is_pure_barrel_source};
use crate::imports::edges::{SourceFile, cwd_realpath};
use crate::imports::paths::basename;
use crate::imports::repository::graph::build_import_graph_arc_at;
use crate::reports::findings::{Finding, Severity};

use graph::{
    Neighbors, Nodes, Outgoing, candidate_dirs, clusters_of, dense_dirs, dir_of_path, edge_inits, outgoing_graph,
};
use traversal::active_neighbors;

const CHECK_ID: &str = "STR-12";
const MIN_CLUSTER_SIZE: usize = 2;
const MIN_CLUSTERS: usize = 2;
const ERROR_CLUSTERS: usize = 3;
const PARALLEL_BARREL_THRESHOLD: usize = 8;

pub const CHECK: PathCheck = PathCheck {
    languages: crate::checks::definitions::SOURCE_LANGUAGES,
    check_id: CHECK_ID,
    anchor: FindingScope::File,
    facts: &[Fact::Imports],
    title: "Mixed Features in Directory",
    summary: concat!(
        "Non-exempt directories holding two or more disconnected multi-file import clusters (excluding pure ",
        "barrel re-export files), proving separate features live flat in the same folder. Warning for 2 groups, ",
        "error for 3 or more."
    ),
    run: check_feature_cohesion,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::path(
    "src/flat/alpha_a.rs",
    &[
        ("src/lib.rs", "pub mod flat;\n"),
        (
            "src/flat/mod.rs",
            "pub mod alpha_a;\npub mod alpha_b;\npub mod beta_a;\npub mod beta_b;\n",
        ),
        (
            "src/flat/alpha_a.rs",
            "use crate::flat::alpha_b::step;\npub fn run(v: u64) -> u64 { step(v) }\n",
        ),
        ("src/flat/alpha_b.rs", "pub fn step(v: u64) -> u64 { v + 1 }\n"),
        (
            "src/flat/beta_a.rs",
            "use crate::flat::beta_b::step;\npub fn run(v: u64) -> u64 { step(v) }\n",
        ),
        ("src/flat/beta_b.rs", "pub fn step(v: u64) -> u64 { v + 2 }\n"),
    ],
));

fn group_names(cluster: &[&str]) -> String {
    format!(
        "({})",
        cluster
            .iter()
            .map(|path| base_name(path))
            .collect::<Vec<_>>()
            .join(", ")
    )
}

fn feature_clusters<'a>(files: &[&'a str], neighbors: &Neighbors<'a>) -> Vec<Vec<&'a str>> {
    let connected: Nodes<'a> = files
        .iter()
        .copied()
        .filter(|file| neighbors.contains_key(*file))
        .collect();
    if connected.len() < MIN_CLUSTER_SIZE * MIN_CLUSTERS {
        return Vec::new();
    }
    clusters_of(&connected, neighbors)
        .into_iter()
        .filter(|cluster| cluster.len() >= MIN_CLUSTER_SIZE)
        .collect()
}

fn build_finding<'a>(
    directory: &str,
    files: &[&'a str],
    clusters: &[Vec<&'a str>],
    checked: &Nodes<'_>,
) -> Option<Finding> {
    let groups = clusters
        .iter()
        .map(|cluster| group_names(cluster))
        .collect::<Vec<_>>()
        .join(", ");
    let severity = if clusters.len() >= ERROR_CLUSTERS {
        Severity::Error
    } else {
        Severity::Warning
    };
    let path = files.iter().copied().filter(|path| checked.contains(*path)).min()?;
    Some(finding(
        path,
        1,
        CHECK_ID,
        severity,
        format!(
            "directory '{directory}' holds {} disconnected feature groups {groups}; move each feature into its own subdirectory",
            clusters.len()
        ),
    ))
}

fn directory_finding<'a>(
    directory: &str,
    files: &[&'a str],
    outgoing: &Outgoing<'a>,
    checked: &Nodes<'_>,
) -> Option<Finding> {
    let direct: Nodes<'a> = files.iter().copied().collect();
    let neighbors = active_neighbors(files, &direct, outgoing, directory);
    if neighbors.len() < MIN_CLUSTER_SIZE * MIN_CLUSTERS {
        return None;
    }
    let clusters = feature_clusters(files, &neighbors);
    if clusters.len() < MIN_CLUSTERS {
        return None;
    }
    build_finding(directory, files, &clusters, checked)
}

fn parse_python_barrels<'a>(python_inits: Vec<(&'a str, &'a SourceFile)>) -> Vec<&'a str> {
    if python_inits.len() >= PARALLEL_BARREL_THRESHOLD {
        return python_inits
            .into_par_iter()
            .filter(|(_, source)| is_pure_barrel_source(source))
            .map(|(path, _)| path)
            .collect();
    }
    python_inits
        .into_iter()
        .filter(|(_, source)| is_pure_barrel_source(source))
        .map(|(path, _)| path)
        .collect()
}

fn collect_barrels<'a>(
    sources: &'a FxHashMap<String, SourceFile>,
    edges: &'a [crate::imports::edges::ImportEdge],
) -> Nodes<'a> {
    let mut barrels = Nodes::default();
    let mut python_inits = Vec::new();
    let mut has_init = false;
    for (path, source) in sources {
        let name = basename(path);
        if name == PACKAGE_INIT {
            has_init = true;
            python_inits.push((path.as_str(), source));
        } else if name.starts_with("index.") && SCRIPT_INDEX_NAMES.contains(&name) {
            barrels.insert(path.as_str());
        }
    }
    if has_init {
        let used = edge_inits(edges);
        let dense = dense_dirs(sources);
        python_inits.retain(|(path, _)| used.contains(*path) || dense.contains(&dir_of_path(path)));
        barrels.extend(parse_python_barrels(python_inits));
    }
    barrels
}

pub(crate) fn check_feature_cohesion_at(paths: &[String], base: &str) -> Vec<Finding> {
    let checked: Nodes<'_> = paths.iter().map(String::as_str).collect();
    let graph = build_import_graph_arc_at(paths, base);
    if graph.edges.is_empty() {
        return Vec::new();
    }
    let barrels = collect_barrels(&graph.sources, &graph.edges);
    let candidates = candidate_dirs(&graph.sources, &barrels, &checked);
    if candidates.is_empty() {
        return Vec::new();
    }
    let outgoing = outgoing_graph(&graph.edges, &barrels);
    candidates
        .par_iter()
        .filter_map(|(directory, files)| directory_finding(directory, files, &outgoing, &checked))
        .collect()
}

pub(crate) fn check_feature_cohesion(ctx: &PathCheckContext) -> Vec<Finding> {
    check_feature_cohesion_at(ctx.files, &cwd_realpath())
}
