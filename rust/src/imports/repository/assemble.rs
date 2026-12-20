use std::sync::Arc;

use rustc_hash::FxHashMap;

use super::shared::{SeededImports, current_session};
use crate::imports::edges::{ImportEdge, SourceFile};
use crate::imports::graph_cache::{GraphEdgeCache, get_session_cache_root};
use crate::imports::python_imports::read_all_python_edges;
use crate::imports::python_statements::PythonImport;
use crate::imports::repository::session::ImportGraph;
use crate::imports::rust_imports::{RustImport, read_rust_split_edges};
use crate::imports::script_imports::edges::read_script_edges;

pub(crate) fn into_graph(graph: Arc<ImportGraph>) -> ImportGraph {
    Arc::try_unwrap(graph).unwrap_or_else(|shared| (*shared).clone())
}

fn edge_files<'a>(
    paths: impl Iterator<Item = &'a String>,
    source_map: &FxHashMap<String, SourceFile>,
) -> Vec<SourceFile> {
    paths
        .filter(|path| source_map.contains_key(*path))
        .map(|path| SourceFile::lazy(path.clone()))
        .collect()
}

fn source_map(sources: FxHashMap<String, Option<SourceFile>>) -> FxHashMap<String, SourceFile> {
    sources
        .into_iter()
        .filter_map(|(path, source)| Some((path, source?)))
        .collect()
}

fn read_python(files: &[SourceFile], imports: &FxHashMap<String, Vec<PythonImport>>) -> Vec<ImportEdge> {
    if files.is_empty() {
        return Vec::new();
    }
    read_all_python_edges(files, Some(imports))
}

fn read_scripts(files: &[SourceFile], imports: &FxHashMap<String, Vec<(String, usize)>>) -> Vec<ImportEdge> {
    if files.is_empty() {
        return Vec::new();
    }
    read_script_edges(files, Some(imports))
}

struct LanguageInputs<'a> {
    py: &'a [SourceFile],
    python: &'a FxHashMap<String, Vec<PythonImport>>,
    sc: &'a [SourceFile],
    scripts: &'a FxHashMap<String, Vec<(String, usize)>>,
    rs: &'a [SourceFile],
    rust: &'a FxHashMap<String, Vec<RustImport>>,
}

fn resolve_uncached(inputs: LanguageInputs<'_>) -> (Vec<ImportEdge>, Vec<ImportEdge>) {
    let (mut edges, (script_edges, (use_edges, rust_mod_edges))) = rayon::join(
        || read_python(inputs.py, inputs.python),
        || {
            rayon::join(
                || read_scripts(inputs.sc, inputs.scripts),
                || read_rust_split_edges(inputs.rs, inputs.rust),
            )
        },
    );
    edges.extend(script_edges);
    edges.extend(use_edges);
    (edges, rust_mod_edges)
}

fn resolve_graph(
    sources: FxHashMap<String, SourceFile>,
    inputs: LanguageInputs<'_>,
    base: Option<&str>,
) -> ImportGraph {
    if let Some(root) = current_session().and_then(get_session_cache_root) {
        return GraphEdgeCache::open_at(&root, base)
            .resolve_all(
                inputs.py,
                inputs.python,
                inputs.sc,
                inputs.scripts,
                inputs.rs,
                inputs.rust,
            )
            .into_graph(sources);
    }
    let (edges, rust_mod_edges) = resolve_uncached(inputs);
    ImportGraph {
        sources,
        edges,
        rust_mod_edges,
    }
}

pub(crate) fn assemble_graph(
    sources: FxHashMap<String, Option<SourceFile>>,
    python: &FxHashMap<String, Vec<PythonImport>>,
    scripts: &FxHashMap<String, Vec<(String, usize)>>,
    rust: &FxHashMap<String, Vec<RustImport>>,
    base: Option<&str>,
) -> ImportGraph {
    let sources = source_map(sources);
    let py = edge_files(python.keys(), &sources);
    let sc = edge_files(scripts.keys(), &sources);
    let rs = edge_files(rust.keys(), &sources);
    let inputs = LanguageInputs {
        py: &py,
        python,
        sc: &sc,
        scripts,
        rs: &rs,
        rust,
    };
    resolve_graph(sources, inputs, base)
}

pub(crate) fn assemble_seeded_graph(expanded: Vec<String>, seeds: &SeededImports, base: Option<&str>) -> ImportGraph {
    let mut sources = FxHashMap::with_capacity_and_hasher(expanded.len(), Default::default());
    let (mut py, mut sc, mut rs) = (Vec::new(), Vec::new(), Vec::new());
    for path in expanded {
        if sources.contains_key(&path) {
            continue;
        }
        let target = if path.ends_with(".py") {
            &mut py
        } else if path.ends_with(".rs") {
            &mut rs
        } else {
            &mut sc
        };
        target.push(SourceFile::lazy(path.clone()));
        sources.insert(path.clone(), SourceFile::lazy(path));
    }
    let inputs = LanguageInputs {
        py: &py,
        python: &seeds.python,
        sc: &sc,
        scripts: &seeds.scripts,
        rs: &rs,
        rust: &seeds.rust,
    };
    resolve_graph(sources, inputs, base)
}
