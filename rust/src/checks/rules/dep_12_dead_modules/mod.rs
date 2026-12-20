mod findings;
#[cfg(test)]
mod integration_tests;
mod roots;
mod rust;
#[cfg(test)]
mod tests;

use std::collections::BTreeSet;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::checks::definitions::{Fact, FindingScope, PathCheck, PathCheckContext, SOURCE_LANGUAGES};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::imports::edges::{ImportEdge, SourceFile, cwd_realpath};
use crate::imports::paths::dirname;
use crate::imports::repository::graph::build_import_graph_arc_at;
use crate::reports::findings::Finding;
use roots::discover_fast_roots;
use roots::manifest::{find_python_content_roots, manifest_roots};
use rust::is_rust_root;

const PYTHON_INIT: &str = "__init__.py";
const INIT_SUFFIX: &str = "/__init__.py";

pub const CHECK: PathCheck = PathCheck {
    languages: SOURCE_LANGUAGES,
    check_id: "DEP-12",
    anchor: FindingScope::FileWithLine,
    facts: &[Fact::Graph],
    title: "Unreachable Production Modules",
    summary: "Production modules unreachable from discovered entrypoints (pyproject scripts/entry-points, \
              package.json main/module/bin/exports, index.html scripts, standard entrypoint filenames/folders, \
              __main__ guards, package root __init__.py with __all__, Rust crate roots, bin/examples/benches \
              targets and build scripts, or contract.entrypoints) with zero importers or only test importers. \
              Skips tests, pure barrels, and repositories with no discovered entrypoints.",
    run,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::path(
    "src/orphan.rs",
    &[
        ("src/lib.rs", "pub fn entry() -> u64 { 1 }\n"),
        ("src/orphan.rs", "pub fn unused(v: u64) -> u64 { v + 1 }\n"),
    ],
));

fn starting_points<'a>(fast_roots: &'a BTreeSet<String>, sources: &'a FxHashMap<String, SourceFile>) -> Vec<&'a str> {
    fast_roots
        .iter()
        .map(String::as_str)
        .chain(sources.keys().map(String::as_str).filter(|path| is_rust_root(path)))
        .collect()
}

fn is_python_init(path: &str) -> bool {
    path == PYTHON_INIT || path.ends_with(INIT_SUFFIX)
}

fn enqueue<'a>(
    targets: impl IntoIterator<Item = &'a str>,
    reachable: &mut FxHashSet<&'a str>,
    pending: &mut Vec<&'a str>,
) {
    for target in targets {
        if reachable.insert(target) {
            pending.push(target);
        }
    }
}

fn enqueue_parent_inits<'a>(
    path: &str,
    dir_inits: &FxHashMap<&'a str, &'a str>,
    reachable: &mut FxHashSet<&'a str>,
    pending: &mut Vec<&'a str>,
) {
    let mut directory = dirname(path);
    while !directory.is_empty() && directory != "/" {
        if let Some(init) = dir_inits.get(directory).copied()
            && reachable.insert(init)
        {
            pending.push(init);
        }
        directory = dirname(directory);
    }
    if let Some(init) = dir_inits.get("").copied()
        && reachable.insert(init)
    {
        pending.push(init);
    }
}

fn expand_reachable<'a>(
    starts: impl IntoIterator<Item = &'a str>,
    outgoing: &FxHashMap<&'a str, Vec<&'a str>>,
    dir_inits: &FxHashMap<&'a str, &'a str>,
    reachable: &mut FxHashSet<&'a str>,
) {
    let mut pending: Vec<&'a str> = starts.into_iter().filter(|path| reachable.insert(*path)).collect();
    while let Some(current) = pending.pop() {
        if let Some(neighbors) = outgoing.get(current) {
            enqueue(neighbors.iter().copied(), reachable, &mut pending);
        }
        if !dir_inits.is_empty() && current.ends_with(".py") {
            enqueue_parent_inits(current, dir_inits, reachable, &mut pending);
        }
    }
}

fn build_outgoing<'a>(edges: &'a [ImportEdge], rust_mod_edges: &'a [ImportEdge]) -> FxHashMap<&'a str, Vec<&'a str>> {
    let mut outgoing: FxHashMap<&'a str, Vec<&'a str>> =
        FxHashMap::with_capacity_and_hasher((edges.len() + rust_mod_edges.len()) / 4, Default::default());
    for edge in edges.iter().chain(rust_mod_edges) {
        if edge.source != edge.target {
            outgoing
                .entry(edge.source.as_str())
                .or_default()
                .push(edge.target.as_str());
        }
    }
    outgoing
}

fn python_dir_inits(sources: &FxHashMap<String, SourceFile>) -> FxHashMap<&str, &str> {
    sources
        .iter()
        .filter(|(path, _)| is_python_init(path))
        .map(|(path, _)| (dirname(path), path.as_str()))
        .collect()
}

fn compute_reachable<'a>(
    graph: &'a crate::imports::repository::session::ImportGraph,
    starts: &[&'a str],
    python_candidates: Vec<String>,
) -> Option<FxHashSet<&'a str>> {
    let (outgoing, dir_inits) = (
        build_outgoing(&graph.edges, &graph.rust_mod_edges),
        python_dir_inits(&graph.sources),
    );
    let mut reachable: FxHashSet<&str> = FxHashSet::default();
    expand_reachable(starts.iter().copied(), &outgoing, &dir_inits, &mut reachable);
    let remaining: Vec<String> = python_candidates
        .into_iter()
        .filter(|path| !reachable.contains(path.as_str()))
        .collect();
    let content_roots = find_python_content_roots(&remaining, &graph.sources);
    if starts.is_empty() && content_roots.is_empty() {
        return None;
    }
    expand_reachable(
        content_roots
            .iter()
            .filter_map(|path| graph.sources.get_key_value(path).map(|(key, _)| key.as_str())),
        &outgoing,
        &dir_inits,
        &mut reachable,
    );
    Some(reachable)
}

pub(super) fn run_at(paths: &[String], checked_paths: &[String], current: &str) -> Vec<Finding> {
    if paths.is_empty() {
        return Vec::new();
    }
    let graph = build_import_graph_arc_at(paths, current);
    let has_edges = !graph.edges.is_empty() || !graph.rust_mod_edges.is_empty();
    let manifest = manifest_roots(paths, &graph.sources, current);
    let (fast_roots, python_candidates) = discover_fast_roots(&graph.sources, has_edges, manifest);
    let starts = starting_points(&fast_roots, &graph.sources);
    if starts.is_empty() && python_candidates.is_empty() {
        return Vec::new();
    }
    let Some(reachable) = compute_reachable(&graph, &starts, python_candidates) else {
        return Vec::new();
    };
    findings::for_paths(
        paths,
        checked_paths,
        &graph.sources,
        &graph.edges,
        &graph.rust_mod_edges,
        &reachable,
    )
}

pub(crate) fn run(ctx: &PathCheckContext<'_>) -> Vec<Finding> {
    run_at(ctx.graph_files.unwrap_or(ctx.files), ctx.files, &cwd_realpath())
}
