use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use super::facts::{PYTHON_SUFFIX, RUST_SUFFIX};
use super::facts::{dash_m_modules, is_test};
use super::resolve::{parent_inits, resolve_module};
use crate::imports::barrels::PACKAGE_INIT;
use crate::imports::edges::SourceFile;
use crate::imports::repository::session::ImportGraph;
use crate::reports::outcomes::Outcome;
use crate::syntax::rust_test_scope::has_rust_inline_tests;

const PARALLEL_INLINE_THRESHOLD: usize = 8;

fn is_package_init(path: &str) -> bool {
    path == PACKAGE_INIT
        || path
            .strip_suffix(PACKAGE_INIT)
            .is_some_and(|prefix| prefix.ends_with('/'))
}

fn cached_inline_test(path: &str, outcomes: &FxHashMap<String, Outcome>) -> Option<bool> {
    match outcomes.get(path) {
        Some(Outcome::Checked(checked)) => checked.rust_inline_tests,
        _ => None,
    }
}

fn scan_uncached_inline(uncached: &[(&String, &SourceFile)]) -> Vec<String> {
    if uncached.len() >= PARALLEL_INLINE_THRESHOLD {
        return uncached
            .par_iter()
            .filter(|(_, source)| has_rust_inline_tests(source.text()))
            .map(|(path, _)| (*path).clone())
            .collect();
    }
    uncached
        .iter()
        .filter(|(_, source)| has_rust_inline_tests(source.text()))
        .map(|(path, _)| (*path).clone())
        .collect()
}

pub(super) fn test_roots(
    graph: &ImportGraph,
    outcomes: &FxHashMap<String, Outcome>,
    directory_cache: &mut FxHashMap<String, bool>,
) -> FxHashSet<String> {
    let mut roots: FxHashSet<String> = graph
        .sources
        .keys()
        .filter(|path| is_test(path, directory_cache))
        .cloned()
        .collect();
    let mut uncached: Vec<(&String, &SourceFile)> = Vec::new();
    for (path, source) in &graph.sources {
        if !path.ends_with(RUST_SUFFIX) || roots.contains(path) {
            continue;
        }
        match cached_inline_test(path, outcomes) {
            Some(true) => {
                roots.insert(path.clone());
            }
            Some(false) => {}
            None => uncached.push((path, source)),
        }
    }
    if !uncached.is_empty() {
        roots.extend(scan_uncached_inline(&uncached));
    }
    roots
}

pub(super) fn sorted_files(roots: &FxHashSet<String>) -> Vec<String> {
    let mut files: Vec<String> = roots.iter().filter(|path| !is_package_init(path)).cloned().collect();
    files.sort();
    files
}

fn batch_dash_m(batch: &[String], sources: &FxHashMap<String, SourceFile>) -> Vec<(String, Vec<String>)> {
    let extract = |path: &String| -> Option<(String, Vec<String>)> {
        let modules = dash_m_modules(path, sources.get(path)?.text());
        (!modules.is_empty()).then(|| (path.clone(), modules))
    };
    if batch.len() >= PARALLEL_INLINE_THRESHOLD {
        return batch.par_iter().filter_map(extract).collect();
    }
    batch.iter().filter_map(extract).collect()
}

fn enqueue<'b>(
    targets: impl IntoIterator<Item = &'b str>,
    visited: &mut FxHashSet<String>,
    pending: &mut Vec<String>,
    skip: &str,
) {
    for target in targets {
        if target != skip && !visited.contains(target) {
            let owned = target.to_string();
            visited.insert(owned.clone());
            pending.push(owned);
        }
    }
}

struct Walk<'a> {
    sources: &'a FxHashMap<String, SourceFile>,
    outgoing: FxHashMap<&'a str, Vec<&'a str>>,
    inits: FxHashSet<String>,
    directories: FxHashMap<String, Vec<String>>,
    by_name: FxHashMap<String, Vec<String>>,
    resolved: FxHashMap<String, Vec<String>>,
    visited: FxHashSet<String>,
    pending: Vec<String>,
}

impl<'a> Walk<'a> {
    fn new(graph: &'a ImportGraph, starts: &[String]) -> Self {
        let mut outgoing: FxHashMap<&'a str, Vec<&'a str>> = FxHashMap::default();
        for edge in graph.edges.iter().chain(&graph.rust_mod_edges) {
            if edge.source != edge.target {
                outgoing
                    .entry(edge.source.as_str())
                    .or_default()
                    .push(edge.target.as_str());
            }
        }
        Self {
            sources: &graph.sources,
            outgoing,
            inits: graph
                .sources
                .keys()
                .filter(|path| is_package_init(path))
                .cloned()
                .collect(),
            directories: FxHashMap::default(),
            by_name: FxHashMap::default(),
            resolved: FxHashMap::default(),
            visited: starts.iter().cloned().collect(),
            pending: starts.to_vec(),
        }
    }

    fn run(mut self) -> FxHashSet<String> {
        let mut py_batch = Vec::new();
        while !self.pending.is_empty() {
            while let Some(current) = self.pending.pop() {
                self.follow(&current, &mut py_batch);
            }
            self.enqueue_dash_m(&mut py_batch);
        }
        self.visited
    }

    fn follow(&mut self, current: &str, py_batch: &mut Vec<String>) {
        let neighbors = self.outgoing.get(current).map_or(&[][..], Vec::as_slice);
        enqueue(neighbors.iter().copied(), &mut self.visited, &mut self.pending, "");
        if !current.ends_with(PYTHON_SUFFIX) {
            return;
        }
        let directory = current
            .rfind('/')
            .filter(|slash| *slash > 0)
            .map_or("", |slash| &current[..slash]);
        let parents = parent_inits(directory, &self.inits, &mut self.directories);
        enqueue(
            parents.iter().map(String::as_str),
            &mut self.visited,
            &mut self.pending,
            "",
        );
        if self.sources.contains_key(current) {
            py_batch.push(current.to_string());
        }
    }

    fn enqueue_dash_m(&mut self, py_batch: &mut Vec<String>) {
        if py_batch.is_empty() {
            return;
        }
        let discovered = batch_dash_m(py_batch, self.sources);
        py_batch.clear();
        for (current, modules) in discovered {
            for module in modules {
                let targets = resolve_module(&module, self.sources, &mut self.by_name, &mut self.resolved);
                enqueue(
                    targets.iter().map(String::as_str),
                    &mut self.visited,
                    &mut self.pending,
                    &current,
                );
            }
        }
    }
}

pub(super) fn reachable_from(starts: &[String], graph: &ImportGraph) -> FxHashSet<String> {
    Walk::new(graph, starts).run()
}
