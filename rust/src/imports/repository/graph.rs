//! Full repository import graph assembly.

use rustc_hash::FxHashMap;

use crate::imports::edges::SourceFile;
use crate::imports::import_cache::ImportCache;
use crate::imports::python_imports::read_all_python_edges;
use crate::imports::repository::files::{
    expand_repository_files, expand_repository_files_with, expand_repository_files_with_current,
};
use crate::imports::repository::session::{GraphSession, ImportGraph, StatMap};
use crate::imports::repository::sources::{graph_sources, graph_sources_at};
use crate::imports::script_imports::edges::read_script_edges;
use crate::imports::script_imports::targets::SCRIPT_SUFFIXES;

pub fn graph_suffixes() -> Vec<&'static str> {
    let mut suffixes: Vec<&'static str> = SCRIPT_SUFFIXES.to_vec();
    suffixes.push(".py");
    suffixes
}

fn finish_graph(
    session: Option<&mut GraphSession>,
    cache: Option<&mut ImportCache>,
    expanded: Vec<String>,
    stats: StatMap,
    base: Option<&str>,
) -> ImportGraph {
    let sources = match base {
        Some(base) => graph_sources_at(&expanded, cache, &stats, Some(base)),
        None => graph_sources(&expanded, cache, &stats),
    };
    if let Some(session) = session {
        session.remember_sources(sources.sources.clone());
        session.remember_imports(sources.python.clone(), sources.scripts.clone());
    }
    let source_map: FxHashMap<String, SourceFile> = sources
        .sources
        .iter()
        .filter_map(|(path, source)| source.as_ref().map(|source| (path.clone(), source.clone())))
        .collect();
    let python_files: Vec<SourceFile> = sources
        .python
        .keys()
        .filter_map(|path| source_map.get(path).cloned())
        .collect();
    let script_files: Vec<SourceFile> = sources
        .scripts
        .keys()
        .filter_map(|path| source_map.get(path).cloned())
        .collect();
    let mut edges = Vec::new();
    if !python_files.is_empty() {
        edges.extend(read_all_python_edges(&python_files, Some(&sources.python)));
    }
    if !script_files.is_empty() {
        edges.extend(read_script_edges(&script_files, Some(&sources.scripts)));
    }
    ImportGraph {
        sources: source_map,
        edges,
    }
}

/// Build a graph for an explicit repository root without a session cache.
pub fn build_import_graph_at(paths: &[String], current: &str, mut cache: Option<&mut ImportCache>) -> ImportGraph {
    let suffixes = graph_suffixes();
    let (expanded, stats) = expand_repository_files_with_current(paths, true, Some(&suffixes), current);
    let graph = finish_graph(None, cache.as_deref_mut(), expanded, stats, Some(current));
    if let Some(cache) = cache {
        cache.save();
    }
    graph
}

pub fn build_import_graph(paths: &[String]) -> ImportGraph {
    let current = crate::imports::edges::cwd_realpath();
    build_import_graph_at(paths, &current, None)
}

/// Build through a session so listings, sources, and the graph itself are
/// cached for the duration of the scan.
pub fn build_import_graph_with_session(session: &mut GraphSession, paths: &[String]) -> ImportGraph {
    let suffixes = graph_suffixes();
    let (expanded, stats) = expand_repository_files_with(session, paths, true, Some(&suffixes));
    let mut cache = ImportCache::open();
    let graph = finish_graph(Some(session), cache.as_mut(), expanded, stats, None);
    if let Some(cache) = cache.as_mut() {
        cache.save();
    }
    graph
}

/// Uncached graph for an explicit set of paths.
pub fn repository_import_graph(paths: &[String]) -> ImportGraph {
    let current = crate::imports::edges::cwd_realpath();
    build_import_graph_at(paths, &current, None)
}

pub fn repository_import_graph_in(session: &mut GraphSession, paths: &[String]) -> ImportGraph {
    if !session.is_active() {
        return repository_import_graph(paths);
    }
    session.cached_graph(paths, |session| build_import_graph_with_session(session, paths))
}

/// Convenience for callers that only need edges.
pub fn repository_import_edges(paths: &[String]) -> Vec<crate::imports::edges::ImportEdge> {
    repository_import_graph(paths).edges
}

/// Full expansion followed by source extraction, without edge resolution.
pub fn repository_import_data(paths: &[String]) -> (Vec<String>, StatMap) {
    let suffixes = graph_suffixes();
    expand_repository_files(paths, false, Some(&suffixes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::process::Command;

    struct TempRepo(PathBuf);

    impl TempRepo {
        fn new(label: &str) -> Self {
            static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let counter = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("pristine-graph-{}-{}-{}", std::process::id(), label, counter));
            std::fs::create_dir_all(&path).expect("temp");
            let status = Command::new("git")
                .arg("-C")
                .arg(&path)
                .args(["init", "--quiet"])
                .status()
                .expect("git");
            assert!(status.success());
            Self(path)
        }

        fn path(&self) -> String {
            std::fs::canonicalize(&self.0)
                .unwrap_or_else(|_| self.0.clone())
                .to_string_lossy()
                .into_owned()
        }

        fn write(&self, name: &str, contents: &str) {
            let path = self.0.join(name);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("parents");
            }
            std::fs::write(path, contents).expect("write");
        }
    }

    impl Drop for TempRepo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn builds_python_and_script_edges() {
        let repo = TempRepo::new("edges");
        repo.write("app/main.py", "import pkg.helper\n");
        repo.write("pkg/__init__.py", "");
        repo.write("pkg/helper.py", "value = 1\n");
        repo.write("src/app.ts", "import './util';\n");
        repo.write("src/util.ts", "export const u = 1;\n");
        let current = repo.path();
        let graph = build_import_graph_at(&[String::from(".")], &current, None);
        let edges: Vec<(&str, &str)> = graph
            .edges
            .iter()
            .map(|edge| (edge.source.as_str(), edge.target.as_str()))
            .collect();
        assert!(edges.contains(&("app/main.py", "pkg/helper.py")));
        assert!(edges.contains(&("src/app.ts", "src/util.ts")));
        assert!(graph.sources.contains_key("app/main.py"));
    }

    #[test]
    fn generated_files_are_excluded_from_sources() {
        let repo = TempRepo::new("generated");
        repo.write("gen.py", "# @generated\nimport os\n");
        repo.write("real.py", "import os\n");
        let current = repo.path();
        let graph = build_import_graph_at(&[String::from(".")], &current, None);
        assert!(!graph.sources.contains_key("gen.py"));
        assert!(graph.sources.contains_key("real.py"));
    }

    #[test]
    fn explicit_paths_are_included_even_when_not_in_git() {
        let repo = TempRepo::new("explicit");
        let current = repo.path();
        let graph = build_import_graph_at(&[String::from("outside.py")], &current, None);
        assert!(graph.sources.is_empty());
        let (files, _) = repository_import_data(&[String::from("outside.py")]);
        assert!(files.contains(&String::from("outside.py")));
    }

    #[test]
    fn graph_suffixes_cover_python_and_scripts() {
        let suffixes = graph_suffixes();
        assert!(suffixes.contains(&".py"));
        for suffix in SCRIPT_SUFFIXES {
            assert!(suffixes.contains(suffix));
        }
    }
}
