mod islands;
mod roots;

use std::collections::{BTreeMap, BTreeSet};

use super::common::is_test_str;
use crate::checks::definitions::{PathCheck, PathCheckContext};
use crate::imports::barrels::{SCRIPT_INDEX_NAMES, is_pure_barrel_source};
use crate::imports::edges::{ImportEdge, cwd_realpath};
use crate::imports::repository::graph::build_import_graph_at;
use crate::reports::findings::{Finding, Severity};
use islands::dead_island_members;
use roots::{discover_fast_roots, find_python_content_roots};

pub const CHECK_ID: &str = "DEP-12";
const PYTHON_INIT: &str = "__init__.py";
const DECLARATION_SUFFIXES: &[&str] = &[".d.ts", ".d.mts", ".d.cts"];
const ZERO_MSG: &str =
    "unreachable production module with zero importers; remove dead code or wire it from an entrypoint";
const TEST_MSG: &str =
    "module is only imported by tests and unreachable from production entrypoints; remove dead code or wire it";
const ISLAND_MSG: &str =
    "module belongs to an unreachable dead import island ({}); remove dead code or wire it from an entrypoint";

fn dir_parent_inits(
    directory: &str,
    inits: &BTreeSet<String>,
    cache: &mut BTreeMap<String, Vec<String>>,
) -> Vec<String> {
    if let Some(cached) = cache.get(directory) {
        return cached.clone();
    }
    let mut found = Vec::new();
    let mut current = directory.to_string();
    while !current.is_empty() {
        let candidate = format!("{current}/{PYTHON_INIT}");
        if inits.contains(&candidate) {
            found.push(candidate);
        }
        current = current
            .rfind('/')
            .filter(|index| *index > 0)
            .map_or(String::new(), |index| current[..index].to_string());
    }
    if inits.contains(PYTHON_INIT) {
        found.push(PYTHON_INIT.to_string());
    }
    cache.insert(directory.to_string(), found.clone());
    found
}

fn enqueue(targets: &[String], reachable: &mut BTreeSet<String>, pending: &mut Vec<String>) {
    for target in targets {
        if reachable.insert(target.clone()) {
            pending.push(target.clone());
        }
    }
}

fn expand_reachable(
    starts: &BTreeSet<String>,
    outgoing: &BTreeMap<String, Vec<String>>,
    inits: &BTreeSet<String>,
    reachable: &mut BTreeSet<String>,
    dir_inits: &mut BTreeMap<String, Vec<String>>,
) {
    let fresh: Vec<String> = starts
        .iter()
        .filter(|path| !reachable.contains(*path))
        .cloned()
        .collect();
    if fresh.is_empty() {
        return;
    }
    reachable.extend(fresh.iter().cloned());
    let mut pending = fresh;
    while let Some(current) = pending.pop() {
        if let Some(neighbors) = outgoing.get(&current) {
            enqueue(neighbors, reachable, &mut pending);
        }
        if !inits.is_empty() && current.ends_with(".py") {
            let directory = current
                .rfind('/')
                .filter(|index| *index > 0)
                .map_or("", |index| &current[..index]);
            let parents = dir_parent_inits(directory, inits, dir_inits);
            enqueue(&parents, reachable, &mut pending);
        }
    }
}

fn build_outgoing(edges: &[ImportEdge]) -> BTreeMap<String, Vec<String>> {
    let mut outgoing: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for edge in edges {
        if edge.source != edge.target {
            outgoing
                .entry(edge.source.clone())
                .or_default()
                .push(edge.target.clone());
        }
    }
    outgoing
}

fn importer_status(
    edges: &[ImportEdge],
    targets: &BTreeSet<String>,
) -> (BTreeSet<String>, BTreeMap<String, BTreeSet<String>>) {
    let mut has_any = BTreeSet::new();
    let mut production: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for edge in edges {
        if !targets.contains(&edge.target) || edge.source == edge.target {
            continue;
        }
        has_any.insert(edge.target.clone());
        if !is_test_str(&edge.source) {
            production
                .entry(edge.target.clone())
                .or_default()
                .insert(edge.source.clone());
        }
    }
    (has_any, production)
}

fn candidate_paths(
    paths: &BTreeSet<String>,
    reachable: &BTreeSet<String>,
    sources: &rustc_hash::FxHashMap<String, crate::imports::edges::SourceFile>,
) -> BTreeSet<String> {
    sources
        .keys()
        .filter(|path| paths.contains(*path) && !reachable.contains(*path))
        .filter(|path| {
            let name = crate::imports::paths::basename(path);
            let lower = name.to_lowercase();
            !SCRIPT_INDEX_NAMES.contains(&name)
                && !DECLARATION_SUFFIXES.iter().any(|suffix| lower.ends_with(suffix))
                && !is_test_str(path)
        })
        .cloned()
        .collect()
}

pub(super) fn run_at(paths: &[String], checked_paths: &[String], current: &str) -> Vec<Finding> {
    if paths.is_empty() {
        return Vec::new();
    }
    let checked: BTreeSet<String> = checked_paths.iter().cloned().collect();
    let target_paths: BTreeSet<String> = paths.iter().cloned().collect();
    let graph = build_import_graph_at(paths, current, None);
    let (fast_roots, python_candidates) = discover_fast_roots(paths, &graph.sources, !graph.edges.is_empty(), current);
    if fast_roots.is_empty() && python_candidates.is_empty() {
        return Vec::new();
    }
    let outgoing = build_outgoing(&graph.edges);
    let inits: BTreeSet<String> = graph
        .sources
        .keys()
        .filter(|path| path.as_str() == PYTHON_INIT || path.ends_with(&format!("/{PYTHON_INIT}")))
        .cloned()
        .collect();
    let mut reachable = BTreeSet::new();
    let mut dir_inits = BTreeMap::new();
    expand_reachable(&fast_roots, &outgoing, &inits, &mut reachable, &mut dir_inits);
    let remaining: Vec<String> = python_candidates
        .into_iter()
        .filter(|path| !reachable.contains(path))
        .collect();
    let content_roots = find_python_content_roots(&remaining, &graph.sources);
    if fast_roots.is_empty() && content_roots.is_empty() {
        return Vec::new();
    }
    expand_reachable(&content_roots, &outgoing, &inits, &mut reachable, &mut dir_inits);
    let unreached = candidate_paths(&target_paths, &reachable, &graph.sources);
    if unreached.is_empty() {
        return Vec::new();
    }
    let (has_any, production) = importer_status(&graph.edges, &unreached);
    let islands = dead_island_members(&unreached, &graph.edges, &production);
    let mut findings = Vec::new();
    for path in unreached {
        if !checked.contains(&path) {
            continue;
        }
        let source = &graph.sources[&path];
        if (path == PYTHON_INIT || path.ends_with(&format!("/{PYTHON_INIT}"))) && is_pure_barrel_source(source) {
            continue;
        }
        let message = if let Some(peers) = islands.get(&path) {
            ISLAND_MSG.replacen("{}", peers, 1)
        } else if !production.contains_key(&path) {
            if has_any.contains(&path) {
                TEST_MSG.to_string()
            } else {
                ZERO_MSG.to_string()
            }
        } else {
            continue;
        };
        findings.push(Finding::code(path, 1, CHECK_ID, Severity::Warning, message));
    }
    findings
}

fn run(ctx: &PathCheckContext<'_>) -> Vec<Finding> {
    run_at(ctx.graph_files.unwrap_or(ctx.files), ctx.files, &cwd_realpath())
}

pub const CHECK: PathCheck = PathCheck {
    check_id: CHECK_ID,
    title: "Unreachable Production Modules",
    summary: "Production modules unreachable from discovered entrypoints (pyproject scripts/entry-points, package.json main/module/bin/exports, index.html scripts, standard entrypoint filenames/folders, __main__ guards, package root __init__.py with __all__, or contract.entrypoints) with zero importers or only test importers. Skips tests, pure barrels, and repositories with no discovered entrypoints.",
    run,
};
