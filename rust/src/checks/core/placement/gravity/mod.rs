mod graph;
#[cfg(test)]
mod tests;

use crate::checks::core::placement::common::{base_name, directory_of, finding};
use crate::checks::definitions::{PathCheck, PathCheckContext};
use crate::contract::Contract;
use crate::imports::edges::cwd_realpath;
use crate::imports::repository::graph::build_import_graph_arc_at;
use crate::reports::findings::{Finding, Severity};

use graph::{
    Adjacency, Classes, Nodes, build_adjacency, gravity_message, has_local_outgoing, in_service_dir, is_shared_folder,
    load_optional_contract, production_importers, single_foreign_consumer, skipped_file, unique_paths,
};

const CHECK_ID: &str = "STR-15";

pub(crate) const CHECK: PathCheck = PathCheck {
    check_id: CHECK_ID,
    title: "Module Ownership and Gravity",
    summary: concat!(
        "Production modules in shared folders or with zero local directory affinity whose only production ",
        "importers live in a single distinct foreign feature directory. Tests, pure barrels, service directories, ",
        "composition roots, and ancestor-descendant relationships are exempt."
    ),
    run: check_module_gravity,
};

fn module_finding<'a>(
    path: &'a str,
    base: &str,
    incoming: &Adjacency<'a>,
    outgoing: &Adjacency<'a>,
    barrels: &Nodes<'a>,
    test_paths: &Nodes<'a>,
    contract: Option<&Contract>,
) -> Option<Finding> {
    let excluded = test_paths.contains(path)
        || barrels.contains(path)
        || !incoming.contains_key(path)
        || skipped_file(base_name(path));
    if excluded {
        return None;
    }
    let file_dir = directory_of(path);
    let importers = production_importers(path, incoming, barrels);
    let consumer_dir = single_foreign_consumer(file_dir, &importers)?;
    if in_service_dir(base, path, file_dir, contract) {
        return None;
    }
    let shared = is_shared_folder(file_dir);
    if !shared && has_local_outgoing(path, file_dir, outgoing) {
        return None;
    }
    let message = gravity_message(path, consumer_dir, shared);
    Some(finding(path, 1, CHECK_ID, Severity::Warning, message))
}

pub(crate) fn check_module_gravity_at(paths: &[String], base: &str) -> Vec<Finding> {
    let graph = build_import_graph_arc_at(paths, base);
    if graph.edges.is_empty() && graph.rust_mod_edges.is_empty() {
        return Vec::new();
    }
    let Classes { barrels, test_paths } = Classes::new(&graph.sources);
    let edges = graph.edges.iter().chain(&graph.rust_mod_edges);
    let (incoming, outgoing) = build_adjacency(edges, &test_paths);
    let contract = load_optional_contract(paths, base);
    unique_paths(paths, &graph.sources)
        .into_iter()
        .filter_map(|path| {
            module_finding(
                path,
                base,
                &incoming,
                &outgoing,
                &barrels,
                &test_paths,
                contract.as_ref(),
            )
        })
        .collect()
}

pub(crate) fn check_module_gravity(ctx: &PathCheckContext) -> Vec<Finding> {
    check_module_gravity_at(ctx.files, &cwd_realpath())
}
