#[cfg(test)]
mod extraction_tests;
mod findings;
mod input;
mod python;
mod rust;
mod symbols;
#[cfg(test)]
mod tests;

use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::checks::core::placement::common::directory_of;
use crate::checks::definitions::{PathCheck, PathCheckContext};
use crate::imports::edges::{ImportEdge, cwd_realpath};
use crate::imports::repository::graph::build_import_graph_arc_at;
use crate::imports::repository::session::ImportGraph;
use crate::reports::findings::Finding;

use findings::{Facts, module_finding};
use input::{Directories, Incoming, excluded, facts_for_path, incoming_edges, one_directory};
use symbols::SymbolCache;

pub use input::{extract_cohesion_facts, extract_cohesion_facts_with_script_specs, extract_cohesion_facts_with_tree};

const CHECK_ID: &str = "STR-19";
const MIN_CLUSTER_SIZE: usize = 2;

type Candidates<'a, 'b> = Vec<(&'a str, &'b [&'a ImportEdge])>;

pub(crate) const CHECK: PathCheck = PathCheck {
    check_id: CHECK_ID,
    title: "Mixed-Concern Modules",
    summary: concat!(
        "Production modules with 4+ public top-level symbols whose intra-file and co-import graph splits into ",
        "2+ multi-symbol clusters consumed by disjoint directories (warning for 2 groups, error for 3+)."
    ),
    run: check_module_cohesion,
};

fn checked_paths<'a>(ctx: &'a PathCheckContext<'_>) -> FxHashSet<&'a str> {
    ctx.files
        .iter()
        .filter(|path| !path.ends_with("__init__.py") && !path.ends_with(".d.ts") && !excluded(path))
        .map(String::as_str)
        .collect()
}

fn collect_candidates<'ctx, 'graph, 'map>(
    ctx: &'ctx PathCheckContext,
    graph: &'graph ImportGraph,
    incoming: &'map Incoming<'graph>,
    dirs: &Directories<'graph>,
    facts: &mut FxHashMap<&'graph str, Facts<'ctx>>,
) -> Candidates<'graph, 'map> {
    let checked = checked_paths(ctx);
    let mut candidates = Vec::new();
    for (path, edges) in incoming {
        if !checked.contains(*path) || edges.len() < MIN_CLUSTER_SIZE || one_directory(edges, dirs) {
            continue;
        }
        let Some(source) = graph.sources.get(*path) else {
            continue;
        };
        let Some(file_facts) = facts_for_path(ctx, path, source) else {
            continue;
        };
        if !file_facts.0.contains('|') {
            continue;
        }
        facts.insert(*path, file_facts);
        candidates.push((*path, edges.as_slice()));
    }
    candidates
}

fn load_needed_facts<'ctx, 'graph, 'map>(
    ctx: &'ctx PathCheckContext,
    graph: &'graph ImportGraph,
    candidates: &Candidates<'graph, 'map>,
    facts: &mut FxHashMap<&'graph str, Facts<'ctx>>,
) {
    let needed: FxHashSet<&str> = candidates
        .iter()
        .flat_map(|(_, edges)| edges.iter())
        .map(|edge| edge.source.as_str())
        .collect();
    for path in needed {
        if facts.contains_key(path) {
            continue;
        }
        let Some(source) = graph.sources.get(path) else {
            continue;
        };
        if let Some(file_facts) = facts_for_path(ctx, path, source) {
            facts.insert(path, file_facts);
        }
    }
}

fn candidate_findings<'ctx, 'graph, 'map>(
    ctx: &'ctx PathCheckContext,
    graph: &'graph ImportGraph,
    candidates: &Candidates<'graph, 'map>,
    facts: &FxHashMap<&'graph str, Facts<'ctx>>,
    dirs: &Directories<'graph>,
) -> Vec<Finding> {
    let mut findings: Vec<Finding> = candidates
        .par_iter()
        .filter_map(|candidate| {
            let (path, edges) = *candidate;
            module_finding(
                path,
                &facts[path].0,
                edges,
                &graph.sources,
                facts,
                dirs,
                &mut SymbolCache::new(ctx),
            )
        })
        .collect();
    findings.sort_by(|first, second| first.path.cmp(&second.path));
    findings
}

pub(crate) fn check_module_cohesion_at(ctx: &PathCheckContext, base: &str) -> Vec<Finding> {
    let graph = build_import_graph_arc_at(ctx.files, base);
    let incoming = incoming_edges(&graph.sources, &graph.edges, ctx.outcomes);
    let dirs: Directories<'_> = incoming
        .values()
        .flatten()
        .map(|edge| (edge.source.as_str(), directory_of(&edge.source)))
        .collect();
    let mut facts = FxHashMap::default();
    let candidates = collect_candidates(ctx, &graph, &incoming, &dirs, &mut facts);
    if candidates.is_empty() {
        return Vec::new();
    }
    load_needed_facts(ctx, &graph, &candidates, &mut facts);
    candidate_findings(ctx, &graph, &candidates, &facts, &dirs)
}

pub(crate) fn check_module_cohesion(ctx: &PathCheckContext) -> Vec<Finding> {
    check_module_cohesion_at(ctx, &cwd_realpath())
}
