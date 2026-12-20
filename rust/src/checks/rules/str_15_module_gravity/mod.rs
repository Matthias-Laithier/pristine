mod contract;
mod graph;
mod rust_index;
mod rust_mod;
mod rust_scan;
#[cfg(test)]
mod rust_tests;
mod rust_usage;
#[cfg(test)]
mod tests;

use std::sync::OnceLock;

use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::checks::core::placement::common::{base_name, directory_of, finding};
use crate::checks::definitions::{Fact, FindingScope, PathCheck, PathCheckContext};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::contract::Contract;
use crate::imports::edges::{SourceFile, cwd_realpath};
use crate::imports::repository::graph::build_import_graph_arc_at;
use crate::reports::findings::{Finding, Severity};

use contract::{in_service_dir, load_optional_contract};
use graph::{
    Adjacency, Nodes, barrels_for, build_adjacency, gravity_message, has_local_outgoing, is_shared_folder,
    production_importers, single_foreign_consumer, skipped_file, test_paths, unique_paths,
};
use rust_index::{RustQualifiedIndex, StemIndex, build_stem_index, module_stem};
use rust_mod::rust_usage_edges;
use rust_usage::{has_foreign_qualified_usage, has_local_outgoing_qualified};

const CHECK_ID: &str = "STR-15";
const PARALLEL_CANDIDATE_THRESHOLD: usize = 16;

pub const CHECK: PathCheck = PathCheck {
    languages: crate::checks::definitions::SOURCE_LANGUAGES,
    check_id: CHECK_ID,
    anchor: FindingScope::FileWithLine,
    facts: &[Fact::Imports],
    title: "Module Ownership and Gravity",
    summary: concat!(
        "Production modules in shared folders or with zero local directory affinity whose only production ",
        "importers live in a single distinct foreign feature directory. Tests, pure barrels, service directories, ",
        "composition roots, and ancestor-descendant relationships are exempt."
    ),
    run: check_module_gravity,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::path(
    "src/shared/only_orders.rs",
    &[
        ("src/lib.rs", "pub mod orders;\npub mod shared;\n"),
        ("src/shared/mod.rs", "pub mod only_orders;\n"),
        ("src/shared/only_orders.rs", "pub fn quote(v: u64) -> u64 { v * 2 }\n"),
        ("src/orders/mod.rs", "pub mod run;\n"),
        (
            "src/orders/run.rs",
            "use crate::shared::only_orders::quote;\npub fn execute(v: u64) -> u64 { quote(v) }\n",
        ),
    ],
));

struct GravityContext<'a> {
    base: &'a str,
    incoming: Adjacency<'a>,
    outgoing: Adjacency<'a>,
    barrels: Nodes<'a>,
    test_paths: Nodes<'a>,
    sources: &'a FxHashMap<String, SourceFile>,
    contract: Option<Contract>,
    stem_index: OnceLock<StemIndex<'a>>,
}

impl<'a> GravityContext<'a> {
    fn stems(&self) -> &StemIndex<'a> {
        self.stem_index
            .get_or_init(|| build_stem_index(self.sources, &self.test_paths))
    }
}

struct Candidate<'a> {
    path: &'a str,
    file_dir: &'a str,
    consumer_dir: &'a str,
    shared: bool,
}

fn candidate_for<'a>(path: &'a str, ctx: &GravityContext<'a>) -> Option<Candidate<'a>> {
    let excluded = ctx.test_paths.contains(path)
        || ctx.barrels.contains(path)
        || !ctx.incoming.contains_key(path)
        || skipped_file(base_name(path));
    if excluded {
        return None;
    }
    let file_dir = directory_of(path);
    let importers = production_importers(path, &ctx.incoming, &ctx.barrels);
    let consumer_dir = single_foreign_consumer(file_dir, &importers)?;
    if in_service_dir(ctx.base, path, file_dir, ctx.contract.as_ref()) {
        return None;
    }
    let shared = is_shared_folder(file_dir);
    if !shared && has_local_outgoing(path, file_dir, &ctx.outgoing) {
        return None;
    }
    if !shared && path.ends_with(".rs") && has_local_outgoing_qualified(path, file_dir, ctx.sources, ctx.stems()) {
        return None;
    }
    Some(Candidate {
        path,
        file_dir,
        consumer_dir,
        shared,
    })
}

fn rust_targets<'a>(candidates: &[Candidate<'a>]) -> (Vec<&'a str>, Vec<(&'a str, &'a str)>) {
    let mut stems = FxHashSet::default();
    let mut pairs = FxHashSet::default();
    for candidate in candidates.iter().filter(|candidate| candidate.path.ends_with(".rs")) {
        if let Some(stem) = module_stem(candidate.path) {
            stems.insert(stem);
            pairs.insert((base_name(candidate.file_dir), stem));
        }
    }
    (stems.into_iter().collect(), pairs.into_iter().collect())
}

fn collect_candidates<'a>(unique: &[&'a str], ctx: &GravityContext<'a>) -> Vec<Candidate<'a>> {
    if unique.len() >= PARALLEL_CANDIDATE_THRESHOLD {
        return unique.par_iter().filter_map(|&path| candidate_for(path, ctx)).collect();
    }
    unique.iter().filter_map(|&path| candidate_for(path, ctx)).collect()
}

fn finalize_candidates<'a>(candidates: Vec<Candidate<'a>>, ctx: &GravityContext<'a>) -> Vec<Finding> {
    let (stems, pairs) = rust_targets(&candidates);
    let index = (!stems.is_empty()).then(|| RustQualifiedIndex::build(ctx.sources, &ctx.test_paths, &stems, &pairs));
    candidates
        .into_iter()
        .filter(|candidate| {
            !candidate.path.ends_with(".rs")
                || index.as_ref().is_none_or(|index| {
                    !has_foreign_qualified_usage(candidate.path, candidate.file_dir, candidate.consumer_dir, index)
                })
        })
        .map(|candidate| {
            let message = gravity_message(candidate.path, candidate.consumer_dir, candidate.shared);
            finding(candidate.path, 1, CHECK_ID, Severity::Warning, message)
        })
        .collect()
}

pub(crate) fn check_module_gravity_at(paths: &[String], base: &str) -> Vec<Finding> {
    let graph = build_import_graph_arc_at(paths, base);
    if graph.edges.is_empty() && graph.rust_mod_edges.is_empty() {
        return Vec::new();
    }
    let tests = test_paths(&graph.sources);
    let rust_edges = rust_usage_edges(&graph.rust_mod_edges, &graph.sources, &tests);
    let edges = graph.edges.iter().chain(rust_edges);
    let (incoming, outgoing) = build_adjacency(edges, &tests);
    let barrels = barrels_for(&outgoing, &graph.sources);
    let ctx = GravityContext {
        base,
        incoming,
        outgoing,
        barrels,
        test_paths: tests,
        sources: &graph.sources,
        contract: load_optional_contract(paths, base),
        stem_index: OnceLock::new(),
    };
    let unique = unique_paths(paths, &graph.sources);
    let candidates = collect_candidates(&unique, &ctx);
    finalize_candidates(candidates, &ctx)
}

pub(crate) fn check_module_gravity(ctx: &PathCheckContext) -> Vec<Finding> {
    check_module_gravity_at(ctx.files, &cwd_realpath())
}
