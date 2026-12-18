mod findings;
mod roots;

use std::collections::BTreeSet;

use rustc_hash::{FxHashMap, FxHashSet};

use super::common::{is_declaration_name, is_test_str};
use crate::checks::definitions::{PathCheck, PathCheckContext};
use crate::imports::barrels::SCRIPT_INDEX_NAMES;
use crate::imports::edges::{ImportEdge, SourceFile, cwd_realpath};
use crate::imports::paths::{basename, dirname};
use crate::imports::repository::graph::build_import_graph_arc_at;
use crate::imports::repository::session::ImportGraph;
use crate::imports::rust_imports::is_rust_test_support;
use crate::reports::findings::Finding;
use roots::discover_fast_roots;
use roots::manifest::{find_python_content_roots, manifest_roots};

pub const CHECK_ID: &str = "DEP-12";
const RUST_SOURCE_ROOTS: &[&str] = &["main.rs", "lib.rs"];
const RUST_TARGET_DIRECTORIES: &[&str] = &["bin", "examples", "benches"];
const PYTHON_INIT: &str = "__init__.py";
const INIT_SUFFIX: &str = "/__init__.py";

pub const CHECK: PathCheck = PathCheck {
    check_id: CHECK_ID,
    title: "Unreachable Production Modules",
    summary: "Production modules unreachable from discovered entrypoints (pyproject scripts/entry-points, \
              package.json main/module/bin/exports, index.html scripts, standard entrypoint filenames/folders, \
              __main__ guards, package root __init__.py with __all__, Rust crate roots, bin/examples/benches \
              targets and build scripts, or contract.entrypoints) with zero importers or only test importers. \
              Skips tests, pure barrels, and repositories with no discovered entrypoints.",
    run,
};

fn is_rust_root(path: &str) -> bool {
    if !path.ends_with(".rs") {
        return false;
    }
    let name = basename(path);
    let directory = dirname(path);
    if name == "build.rs" {
        return true;
    }
    if RUST_SOURCE_ROOTS.contains(&name) {
        return directory.is_empty() || directory == "src" || directory.ends_with("/src");
    }
    directory.split('/').any(|part| RUST_TARGET_DIRECTORIES.contains(&part))
}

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

fn merged_edges(graph: &ImportGraph) -> Vec<ImportEdge> {
    graph.edges.iter().chain(&graph.rust_mod_edges).cloned().collect()
}

fn build_outgoing(edges: &[ImportEdge]) -> FxHashMap<&str, Vec<&str>> {
    let mut outgoing: FxHashMap<&str, Vec<&str>> = FxHashMap::default();
    for edge in edges {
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

fn remaining_candidates(candidates: Vec<String>, reachable: &FxHashSet<&str>) -> Vec<String> {
    candidates
        .into_iter()
        .filter(|path| !reachable.contains(path.as_str()))
        .collect()
}

fn candidate_paths<'a>(
    targets: &FxHashSet<&'a str>,
    reachable: &FxHashSet<&'a str>,
    sources: &'a FxHashMap<String, SourceFile>,
) -> BTreeSet<&'a str> {
    sources
        .keys()
        .map(String::as_str)
        .filter(|path| targets.contains(path) && !reachable.contains(path))
        .filter(|path| {
            let name = basename(path);
            !SCRIPT_INDEX_NAMES.contains(&name)
                && !is_declaration_name(name)
                && !is_test_str(path)
                && !is_rust_test_support(path)
        })
        .collect()
}

pub(super) fn run_at(paths: &[String], checked_paths: &[String], current: &str) -> Vec<Finding> {
    if paths.is_empty() {
        return Vec::new();
    }
    let graph = build_import_graph_arc_at(paths, current);
    let edges = merged_edges(&graph);
    let sources = &graph.sources;
    let manifest = manifest_roots(paths, sources, current);
    let (fast_roots, python_candidates) = discover_fast_roots(sources, !edges.is_empty(), manifest);
    let starts = starting_points(&fast_roots, sources);
    if starts.is_empty() && python_candidates.is_empty() {
        return Vec::new();
    }
    let (outgoing, dir_inits) = (build_outgoing(&edges), python_dir_inits(sources));
    let mut reachable: FxHashSet<&str> = FxHashSet::default();
    expand_reachable(starts.iter().copied(), &outgoing, &dir_inits, &mut reachable);
    let remaining = remaining_candidates(python_candidates, &reachable);
    let content_roots = find_python_content_roots(&remaining, sources);
    if starts.is_empty() && content_roots.is_empty() {
        return Vec::new();
    }
    expand_reachable(
        content_roots.iter().map(String::as_str),
        &outgoing,
        &dir_inits,
        &mut reachable,
    );
    findings::for_paths(paths, checked_paths, sources, &edges, &reachable)
}

fn run(ctx: &PathCheckContext<'_>) -> Vec<Finding> {
    run_at(ctx.graph_files.unwrap_or(ctx.files), ctx.files, &cwd_realpath())
}
