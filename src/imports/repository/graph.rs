use std::path::Path;
use std::sync::Arc;

use super::assemble::{assemble_graph, assemble_seeded_graph, into_graph};
pub use super::shared::{
    SeededImports, SharedGraphSession, enter_shared_graph_session, seed_worker_imports, seed_worker_rust_imports,
    shared_graph_session_active,
};
use super::shared::{all_files_seeded, all_seeded_imports, path_set_digest};
pub(crate) use super::shared::{current_session, seed_all_worker_imports, shared_graph};
use crate::imports::edges::{ImportEdge, cwd_realpath};
use crate::imports::graph_cache::set_session_cache_root;
use crate::imports::import_cache::ImportCache;
use crate::imports::repository::files::{
    expand_repository_files, expand_repository_files_with, expand_repository_files_with_current,
};
use crate::imports::repository::session::{GraphSession, ImportGraph, StatMap};
use crate::imports::repository::sources::{GraphSources, graph_sources, graph_sources_at};
use crate::imports::script_imports::targets::SCRIPT_SUFFIXES;

pub fn seed_graph_cache_root(cache_root: &Path) {
    if let Some(session) = current_session() {
        set_session_cache_root(session, cache_root);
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
    let graph = assemble_graph(sources, &python, &scripts, &rust, base);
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
    let key = (session, base.to_string(), path_set_digest(paths));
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
    if let Some(seeds) = all_seeded_imports(&expanded, Some(current)) {
        return (assemble_seeded_graph(expanded, &seeds, Some(current)), false);
    }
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
