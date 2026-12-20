mod cached;

use std::sync::Arc;

use rayon::prelude::*;
use rustc_hash::FxHashMap;

use crate::imports::edges::{SourceFile, read_source_text};
use crate::imports::import_cache::{ImportCache, ScriptSpec};
use crate::imports::python_statements::{PythonImport, may_have_imports, python_imports};
use crate::imports::repository::session::{StatMap, is_generated};
use crate::imports::repository::shared::{SeededImports, worker_imports};
use crate::imports::rust_imports::{RustImport, extract_rust_imports};
use crate::imports::script_imports::specifiers::raw_script_specifiers;
use crate::syntax::{Language, parse_tree};

const PARALLEL_THRESHOLD: usize = 256;

#[derive(Debug, Default)]
pub struct GraphSources {
    pub sources: FxHashMap<String, Option<SourceFile>>,
    pub python: FxHashMap<String, Vec<PythonImport>>,
    pub scripts: FxHashMap<String, Vec<ScriptSpec>>,
    pub rust: FxHashMap<String, Vec<RustImport>>,
}

enum LoadedSource {
    Python(SourceFile, Vec<PythonImport>),
    Script(SourceFile, Vec<ScriptSpec>),
    Rust(SourceFile, Vec<RustImport>),
    Missing,
}

fn extract_python_imports(text: &str) -> Vec<PythonImport> {
    if !may_have_imports(text) {
        return Vec::new();
    }
    python_imports(text)
}

fn read_path(path: &str, base: Option<&str>) -> String {
    match base {
        Some(base) if !path.starts_with('/') => format!("{base}/{path}"),
        _ => path.to_string(),
    }
}

fn worker_seeds(base: Option<&str>) -> Option<Arc<SeededImports>> {
    let root = base.map_or_else(crate::imports::edges::cwd_realpath, str::to_string);
    worker_imports(&root)
}

fn source_text_from_disk(disk_path: &str) -> Option<String> {
    let text = read_source_text(disk_path)?;
    (!is_generated(&text)).then_some(text)
}

fn source_text(path: &str, base: Option<&str>) -> Option<String> {
    source_text_from_disk(&read_path(path, base))
}

fn may_have_rust_imports(text: &str) -> bool {
    text.contains("use") || text.contains("mod") || text.contains("extern") || text.contains("include")
}

fn insert_loaded(out: &mut GraphSources, path: String, loaded: LoadedSource) {
    let source = match loaded {
        LoadedSource::Python(source, imports) => {
            out.python.insert(path.clone(), imports);
            source
        }
        LoadedSource::Script(source, specs) => {
            out.scripts.insert(path.clone(), specs);
            source
        }
        LoadedSource::Rust(source, imports) => {
            out.rust.insert(path.clone(), imports);
            source
        }
        LoadedSource::Missing => {
            out.sources.insert(path, None);
            return;
        }
    };
    out.sources.insert(path, Some(source));
}

fn load_text_source<T>(
    path: &str,
    base: Option<&str>,
    extract: fn(&str) -> Vec<T>,
    wrap: fn(SourceFile, Vec<T>) -> LoadedSource,
) -> LoadedSource {
    let Some(text) = source_text(path, base) else {
        return LoadedSource::Missing;
    };
    let values = extract(&text);
    wrap(SourceFile::new(path, text), values)
}

fn load_python_source(path: &str, base: Option<&str>, seeds: Option<&SeededImports>) -> LoadedSource {
    if let Some(imports) = seeds.and_then(|seeds| seeds.python.get(path)) {
        return LoadedSource::Python(SourceFile::lazy(path), imports.clone());
    }
    load_text_source(path, base, extract_python_imports, LoadedSource::Python)
}

fn load_script_source(path: &str, base: Option<&str>, seeds: Option<&SeededImports>) -> LoadedSource {
    if let Some(specs) = seeds.and_then(|seeds| seeds.scripts.get(path)) {
        return LoadedSource::Script(SourceFile::lazy(path), specs.clone());
    }
    load_text_source(path, base, raw_script_specifiers, LoadedSource::Script)
}

fn load_rust_from_disk(path: &str, disk_path: &str) -> LoadedSource {
    let Some(text) = source_text_from_disk(disk_path) else {
        return LoadedSource::Missing;
    };
    let imports = if may_have_rust_imports(&text) {
        parse_tree(Language::Rust, text.as_bytes())
            .map(|tree| extract_rust_imports(&text, &tree))
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    LoadedSource::Rust(SourceFile::new(path, text), imports)
}

fn load_rust_source(path: &str, base: Option<&str>, seeds: Option<&SeededImports>) -> LoadedSource {
    if let Some(imports) = seeds.and_then(|seeds| seeds.rust.get(path)) {
        return LoadedSource::Rust(SourceFile::lazy(path), imports.clone());
    }
    load_rust_from_disk(path, &read_path(path, base))
}

fn load_source(path: &str, base: Option<&str>, seeds: Option<&SeededImports>) -> (String, LoadedSource) {
    let source = if path.ends_with(".py") {
        load_python_source(path, base, seeds)
    } else if path.ends_with(".rs") {
        load_rust_source(path, base, seeds)
    } else {
        load_script_source(path, base, seeds)
    };
    (path.to_string(), source)
}

fn parallel_sources(expanded: &[String], base: Option<&str>, seeds: Option<&SeededImports>) -> GraphSources {
    let loaded: Vec<(String, LoadedSource)> = if expanded.len() >= PARALLEL_THRESHOLD {
        expanded.par_iter().map(|path| load_source(path, base, seeds)).collect()
    } else {
        expanded.iter().map(|path| load_source(path, base, seeds)).collect()
    };
    let mut out = GraphSources::default();
    for (path, loaded) in loaded {
        insert_loaded(&mut out, path, loaded);
    }
    out
}

pub fn graph_sources_at(
    expanded: &[String],
    cache: Option<&mut ImportCache>,
    stats: &StatMap,
    base: Option<&str>,
) -> GraphSources {
    let seeds = worker_seeds(base);
    let Some(cache) = cache else {
        return parallel_sources(expanded, base, seeds.as_deref());
    };
    cached::load_cached_sources(expanded, cache, stats, base, seeds.as_deref())
}

pub fn graph_sources(expanded: &[String], cache: Option<&mut ImportCache>, stats: &StatMap) -> GraphSources {
    graph_sources_at(expanded, cache, stats, None)
}
