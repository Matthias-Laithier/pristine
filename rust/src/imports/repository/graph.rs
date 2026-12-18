use std::path::Path;
use std::sync::Arc;

use rustc_hash::FxHashMap;

pub use super::shared::{
    SeededImports, SharedGraphSession, enter_shared_graph_session, seed_worker_imports, seed_worker_rust_imports,
    shared_graph_session_active,
};
use super::shared::{all_files_seeded, edge_files, into_graph, read_python, read_scripts, sorted_paths, source_map};
pub(crate) use super::shared::{current_session, shared_graph};
use crate::imports::edges::{ImportEdge, SourceFile, cwd_realpath};
use crate::imports::import_cache::ImportCache;
use crate::imports::python_statements::PythonImport;
use crate::imports::repository::files::{
    expand_repository_files, expand_repository_files_with, expand_repository_files_with_current,
};
use crate::imports::repository::session::{GraphSession, ImportGraph, StatMap};
use crate::imports::repository::sources::{GraphSources, graph_sources, graph_sources_at};
use crate::imports::rust_imports::{RustImport, read_rust_split_edges};
use crate::imports::script_imports::targets::SCRIPT_SUFFIXES;

type SplitEdges = (Vec<ImportEdge>, Vec<ImportEdge>);

fn read_rust(files: &[SourceFile], imports: &FxHashMap<String, Vec<RustImport>>) -> SplitEdges {
    if files.is_empty() {
        return (Vec::new(), Vec::new());
    }
    read_rust_split_edges(files, imports)
}

fn assemble_graph(
    sources: FxHashMap<String, Option<SourceFile>>,
    python: &FxHashMap<String, Vec<PythonImport>>,
    scripts: &FxHashMap<String, Vec<(String, usize)>>,
    rust: &FxHashMap<String, Vec<RustImport>>,
) -> ImportGraph {
    let sources = source_map(sources);
    let python_files = edge_files(python.keys(), &sources);
    let script_files = edge_files(scripts.keys(), &sources);
    let rust_files = edge_files(rust.keys(), &sources);
    let (python_edges, (script_edges, (use_edges, mod_edges))) = rayon::join(
        || read_python(&python_files, python),
        || rayon::join(|| read_scripts(&script_files, scripts), || read_rust(&rust_files, rust)),
    );
    let mut edges = python_edges;
    edges.extend(script_edges);
    edges.extend(use_edges);
    ImportGraph {
        sources,
        edges,
        rust_mod_edges: mod_edges,
    }
}

fn finish_graph(
    mut session: Option<&mut GraphSession>,
    cache: Option<&mut ImportCache>,
    expanded: Vec<String>,
    stats: StatMap,
    base: Option<&str>,
) -> ImportGraph {
    let GraphSources {
        sources,
        python,
        scripts,
        rust,
    } = match base {
        Some(base) => graph_sources_at(&expanded, cache, &stats, Some(base)),
        None => graph_sources(&expanded, cache, &stats),
    };
    if let Some(session) = session.as_deref_mut() {
        session.remember_sources(sources.clone());
    }
    let graph = assemble_graph(sources, &python, &scripts, &rust);
    if let Some(session) = session {
        session.remember_imports(python, scripts);
        session.remember_rust_imports(rust);
    }
    graph
}

pub fn build_import_graph_arc_at(paths: &[String], base: &str) -> Arc<ImportGraph> {
    let Some(session) = current_session() else {
        return Arc::new(build_graph_at(paths, base, None).0);
    };
    let key = (session, base.to_string(), sorted_paths(paths));
    shared_graph(key, || build_graph_at(paths, base, None).0)
}

pub fn build_import_graph_at(paths: &[String], current: &str, cache: Option<&mut ImportCache>) -> ImportGraph {
    let Some(cache) = cache else {
        return into_graph(build_import_graph_arc_at(paths, current));
    };
    let (graph, cache_used) = build_graph_at(paths, current, Some(&mut *cache));
    if cache_used {
        cache.save();
    }
    graph
}

fn build_graph_at(paths: &[String], current: &str, cache: Option<&mut ImportCache>) -> (ImportGraph, bool) {
    let suffixes = graph_suffixes_for(paths);
    let (expanded, stats) = expand_repository_files_with_current(paths, true, Some(&suffixes), current);
    let cache = if cache.is_some() && all_files_seeded(&expanded, Some(current)) {
        None
    } else {
        cache
    };
    let cache_used = cache.is_some();
    let graph = finish_graph(None, cache, expanded, stats, Some(current));
    (graph, cache_used)
}

pub fn build_import_graph_arc(paths: &[String]) -> Arc<ImportGraph> {
    build_import_graph_arc_at(paths, &cwd_realpath())
}

pub fn build_import_graph(paths: &[String]) -> ImportGraph {
    into_graph(build_import_graph_arc(paths))
}

pub fn build_import_graph_with_session(session: &mut GraphSession, paths: &[String]) -> ImportGraph {
    let suffixes = graph_suffixes_for(paths);
    let (expanded, stats) = expand_repository_files_with(session, paths, true, Some(&suffixes));
    let mut cache = if all_files_seeded(&expanded, None) {
        None
    } else {
        ImportCache::open()
    };
    let graph = finish_graph(Some(session), cache.as_mut(), expanded, stats, None);
    if let Some(cache) = cache.as_mut() {
        cache.save();
    }
    graph
}

pub fn repository_import_graph(paths: &[String]) -> ImportGraph {
    build_import_graph(paths)
}

pub fn repository_import_graph_arc(paths: &[String]) -> Arc<ImportGraph> {
    build_import_graph_arc(paths)
}

pub fn repository_import_graph_in(session: &mut GraphSession, paths: &[String]) -> ImportGraph {
    if !session.is_active() {
        return repository_import_graph(paths);
    }
    session.cached_graph(paths, |session| build_import_graph_with_session(session, paths))
}

pub fn repository_import_edges(paths: &[String]) -> Vec<ImportEdge> {
    repository_import_graph(paths).edges
}

pub fn repository_import_data(paths: &[String]) -> (Vec<String>, StatMap) {
    let suffixes = graph_suffixes_for(paths);
    expand_repository_files(paths, false, Some(&suffixes))
}

fn single_directory(paths: &[String]) -> bool {
    paths.len() == 1 && paths.first().is_some_and(|path| Path::new(path).is_dir())
}

fn concrete_files(paths: &[String], single_directory: bool) -> bool {
    !single_directory && !paths.is_empty() && paths.iter().all(|path| Path::new(path).extension().is_some())
}

pub fn graph_suffixes() -> Vec<&'static str> {
    graph_suffixes_with_rust(true)
}

pub(crate) fn graph_suffixes_for(paths: &[String]) -> Vec<&'static str> {
    let single_directory = single_directory(paths);
    let concrete_files = concrete_files(paths, single_directory);
    if concrete_files && paths.iter().all(|path| path.ends_with(".rs")) {
        return vec![".rs"];
    }
    let has_rust = paths.iter().any(|path| path.ends_with(".rs"));
    let include_rust =
        has_rust || single_directory || (!concrete_files && paths.iter().any(|path| Path::new(path).is_dir()));
    graph_suffixes_with_rust(include_rust)
}

fn graph_suffixes_with_rust(include_rust: bool) -> Vec<&'static str> {
    let mut suffixes: Vec<&'static str> = SCRIPT_SUFFIXES.to_vec();
    suffixes.push(".py");
    suffixes.extend(include_rust.then_some(".rs"));
    suffixes
}
