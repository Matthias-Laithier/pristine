use rustc_hash::{FxHashMap, FxHashSet};

use super::facts::{PYTHON_SUFFIX, RUST_SUFFIX};
use super::facts::{dash_m_modules, is_test};
use super::resolve::{parent_inits, resolve_module};
use crate::imports::barrels::PACKAGE_INIT;
use crate::imports::edges::SourceFile;
use crate::imports::repository::session::ImportGraph;

fn is_package_init(path: &str) -> bool {
    path == PACKAGE_INIT
        || path
            .strip_suffix(PACKAGE_INIT)
            .is_some_and(|prefix| prefix.ends_with('/'))
}

fn is_inline_test(path: &str, source: &SourceFile) -> bool {
    path.ends_with(RUST_SUFFIX) && source.text().contains("#[cfg(test)]")
}

pub(super) fn test_roots(graph: &ImportGraph, directory_cache: &mut FxHashMap<String, bool>) -> FxHashSet<String> {
    let mut roots: FxHashSet<String> = graph
        .sources
        .keys()
        .filter(|path| is_test(path, directory_cache))
        .cloned()
        .collect();
    roots.extend(
        graph
            .sources
            .iter()
            .filter(|(path, source)| is_inline_test(path, source))
            .map(|(path, _)| path.clone()),
    );
    roots
}

pub(super) fn sorted_files(roots: &FxHashSet<String>) -> Vec<String> {
    let mut files: Vec<String> = roots.iter().filter(|path| !is_package_init(path)).cloned().collect();
    files.sort();
    files
}

fn enqueue(targets: &[String], visited: &mut FxHashSet<String>, pending: &mut Vec<String>, skip: &str) {
    for target in targets {
        if target != skip && visited.insert(target.clone()) {
            pending.push(target.clone());
        }
    }
}

struct Walk<'a> {
    sources: &'a FxHashMap<String, SourceFile>,
    outgoing: FxHashMap<String, Vec<String>>,
    inits: FxHashSet<String>,
    directories: FxHashMap<String, Vec<String>>,
    by_name: FxHashMap<String, Vec<String>>,
    resolved: FxHashMap<String, Vec<String>>,
    visited: FxHashSet<String>,
    pending: Vec<String>,
}

impl<'a> Walk<'a> {
    fn new(graph: &'a ImportGraph, starts: &[String]) -> Self {
        let mut outgoing: FxHashMap<String, Vec<String>> = FxHashMap::default();
        for edge in graph.edges.iter().chain(&graph.rust_mod_edges) {
            if edge.source != edge.target {
                outgoing
                    .entry(edge.source.clone())
                    .or_default()
                    .push(edge.target.clone());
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
        while let Some(current) = self.pending.pop() {
            self.follow(&current);
        }
        self.visited
    }

    fn follow(&mut self, current: &str) {
        let neighbors = self.outgoing.get(current).map_or(&[][..], Vec::as_slice);
        enqueue(neighbors, &mut self.visited, &mut self.pending, "");
        if current.ends_with(PYTHON_SUFFIX) {
            self.follow_python(current);
        }
    }

    fn follow_python(&mut self, current: &str) {
        let directory = current
            .rfind('/')
            .filter(|slash| *slash > 0)
            .map_or("", |slash| &current[..slash]);
        let parents = parent_inits(directory, &self.inits, &mut self.directories);
        enqueue(&parents, &mut self.visited, &mut self.pending, "");
        let Some(source) = self.sources.get(current) else {
            return;
        };
        for module in dash_m_modules(current, source.text()) {
            let targets = resolve_module(&module, self.sources, &mut self.by_name, &mut self.resolved);
            enqueue(&targets, &mut self.visited, &mut self.pending, current);
        }
    }
}

pub(super) fn reachable_from(starts: &[String], graph: &ImportGraph) -> FxHashSet<String> {
    Walk::new(graph, starts).run()
}
