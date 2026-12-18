mod graph;
#[cfg(test)]
mod tests;
mod traversal;

use crate::checks::core::placement::common::{base_name, finding};
use crate::checks::definitions::{PathCheck, PathCheckContext};
use crate::imports::barrels::is_pure_barrel_source;
use crate::imports::edges::cwd_realpath;
use crate::imports::repository::graph::build_import_graph_arc_at;
use crate::reports::findings::{Finding, Severity};

use graph::{Neighbors, Nodes, Outgoing, candidate_dirs, clusters_of, outgoing_graph};
use traversal::active_neighbors;

const CHECK_ID: &str = "STR-12";
const MIN_CLUSTER_SIZE: usize = 2;
const MIN_CLUSTERS: usize = 2;
const ERROR_CLUSTERS: usize = 3;

pub(crate) const CHECK: PathCheck = PathCheck {
    check_id: CHECK_ID,
    title: "Mixed Features in Directory",
    summary: concat!(
        "Non-exempt directories holding two or more disconnected multi-file import clusters (excluding pure ",
        "barrel re-export files), proving separate features live flat in the same folder. Warning for 2 groups, ",
        "error for 3 or more."
    ),
    run: check_feature_cohesion,
};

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

pub(crate) fn check_feature_cohesion_at(paths: &[String], base: &str) -> Vec<Finding> {
    let checked: Nodes<'_> = paths.iter().map(String::as_str).collect();
    let graph = build_import_graph_arc_at(paths, base);
    let barrels: Nodes<'_> = graph
        .sources
        .iter()
        .filter(|(_, source)| is_pure_barrel_source(source))
        .map(|(path, _)| path.as_str())
        .collect();
    let candidates = candidate_dirs(&graph.sources, &barrels, &checked);
    if candidates.is_empty() {
        return Vec::new();
    }
    let outgoing = outgoing_graph(&graph.edges, &barrels);
    candidates
        .into_iter()
        .filter_map(|(directory, files)| directory_finding(&directory, &files, &outgoing, &checked))
        .collect()
}

pub(crate) fn check_feature_cohesion(ctx: &PathCheckContext) -> Vec<Finding> {
    check_feature_cohesion_at(ctx.files, &cwd_realpath())
}
