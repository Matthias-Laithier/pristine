use std::borrow::Cow;

use serde_json::Value;

use super::{
    GraphSources, LoadedSource, extract_python_imports, insert_loaded, load_rust_source, parallel_sources, read_path,
    worker_seeds,
};
use crate::imports::edges::{FileSignature, SourceFile, regular_stat, stat_signature};
use crate::imports::import_cache::{
    ImportCache, ScriptSpec, decode_python_imports, decode_script_specifiers, encode_python_imports,
    encode_script_specifiers, read_with_stat,
};
use crate::imports::python_statements::PythonImport;
use crate::imports::repository::session::{StatMap, is_generated};
use crate::imports::repository::shared::SeededImports;
use crate::imports::script_imports::specifiers::raw_script_specifiers;

const PYTHON_CODEC: CacheCodec<PythonImport> = CacheCodec {
    decode: decode_python_imports,
    extract: extract_python_imports,
    encode: encode_python_imports,
};
const SCRIPT_CODEC: CacheCodec<ScriptSpec> = CacheCodec {
    decode: decode_script_specifiers,
    extract: raw_script_specifiers,
    encode: encode_script_specifiers,
};

struct CacheCodec<T> {
    decode: fn(&Value) -> Option<Vec<T>>,
    extract: fn(&str) -> Vec<T>,
    encode: fn(&[T]) -> Vec<Value>,
}

struct CacheContext<'a> {
    base: Option<&'a str>,
    cache: &'a mut ImportCache,
    stats: &'a StatMap,
    seeds: Option<&'a SeededImports>,
}

fn file_meta<'a>(path: &str, read_path: &str, stats: &'a StatMap) -> Option<Cow<'a, std::fs::Metadata>> {
    if stats.contains_key(path) {
        return stats.get(path).and_then(Option::as_ref).map(Cow::Borrowed);
    }
    regular_stat(read_path).map(Cow::Owned)
}

fn record(
    context: &mut CacheContext,
    path: &str,
    signature: Option<FileSignature>,
    read_signature: FileSignature,
    generated: bool,
    encoded: impl FnOnce() -> Vec<Value>,
) {
    let Some(signature) = signature else {
        return;
    };
    context
        .cache
        .record(path, Some(signature), read_signature, generated, encoded());
}

fn load_cached_file<T: Clone>(
    path: &str,
    seeded: Option<&Vec<T>>,
    codec: &CacheCodec<T>,
    context: &mut CacheContext,
) -> Option<(SourceFile, Vec<T>)> {
    if let Some(imports) = seeded {
        return Some((SourceFile::lazy(path), imports.clone()));
    }
    let read_path = read_path(path, context.base);
    let meta = file_meta(path, &read_path, context.stats);
    let signature = meta.as_deref().map(stat_signature);
    let (hit, _) = context.cache.lookup(path, meta.as_deref(), codec.decode, false);
    match hit {
        Some((true, _)) => return None,
        Some((false, imports)) => return Some((SourceFile::lazy(path), imports)),
        None => {}
    }
    let (text, read_signature) = read_with_stat(&read_path)?;
    if is_generated(&text) {
        record(context, path, signature, read_signature, true, Vec::new);
        return None;
    }
    let imports = (codec.extract)(&text);
    record(context, path, signature, read_signature, false, || {
        (codec.encode)(&imports)
    });
    Some((SourceFile::new(path, text), imports))
}

fn load_cached_source(path: &str, context: &mut CacheContext) -> (String, LoadedSource) {
    let loaded = if path.ends_with(".py") {
        load_cached_file(
            path,
            context.seeds.and_then(|seeds| seeds.python.get(path)),
            &PYTHON_CODEC,
            context,
        )
        .map_or(LoadedSource::Missing, |(source, imports)| {
            LoadedSource::Python(source, imports)
        })
    } else if path.ends_with(".rs") {
        load_rust_source(path, context.base, context.seeds)
    } else {
        load_cached_file(
            path,
            context.seeds.and_then(|seeds| seeds.scripts.get(path)),
            &SCRIPT_CODEC,
            context,
        )
        .map_or(LoadedSource::Missing, |(source, specs)| {
            LoadedSource::Script(source, specs)
        })
    };
    (path.to_string(), loaded)
}

fn cached_sources(expanded: &[String], mut context: CacheContext) -> GraphSources {
    let mut out = GraphSources::default();
    for path in expanded {
        let (path, loaded) = load_cached_source(path, &mut context);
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
    let context = CacheContext {
        base,
        cache,
        stats,
        seeds: seeds.as_deref(),
    };
    cached_sources(expanded, context)
}
