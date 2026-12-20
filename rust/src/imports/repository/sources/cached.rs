use std::borrow::Cow;

use rayon::prelude::*;
use serde_json::Value;

use super::{GraphSources, LoadedSource, extract_python_imports, insert_loaded, load_rust_from_disk, read_path};
use crate::imports::edges::{FileSignature, SourceFile, regular_stat, stat_signature};
use crate::imports::import_cache::{
    ImportCache, ScriptSpec, decode_python_imports, decode_script_specifiers, encode_python_imports,
    encode_script_specifiers, read_with_stat,
};
use crate::imports::python_statements::PythonImport;
use crate::imports::repository::session::{StatMap, is_generated};
use crate::imports::repository::shared::SeededImports;
use crate::imports::script_imports::specifiers::raw_script_specifiers;

const PARALLEL_MISS_THRESHOLD: usize = 16;

const PYTHON_CODEC: CacheCodec<PythonImport> = CacheCodec {
    decode: decode_python_imports,
    extract: extract_python_imports,
    encode: encode_python_imports,
    wrap: LoadedSource::Python,
    kind: MissKind::Python,
};
const SCRIPT_CODEC: CacheCodec<ScriptSpec> = CacheCodec {
    decode: decode_script_specifiers,
    extract: raw_script_specifiers,
    encode: encode_script_specifiers,
    wrap: LoadedSource::Script,
    kind: MissKind::Script,
};

struct CacheCodec<T> {
    decode: fn(&Value) -> Option<Vec<T>>,
    extract: fn(&str) -> Vec<T>,
    encode: fn(&[T]) -> Vec<Value>,
    wrap: fn(SourceFile, Vec<T>) -> LoadedSource,
    kind: MissKind,
}

struct CacheContext<'a, 'b> {
    base: Option<&'a str>,
    cache: &'a mut ImportCache,
    stats: &'a StatMap,
    seeds: Option<&'a SeededImports>,
    out: GraphSources,
    misses: Vec<PendingMiss<'b>>,
}

#[derive(Clone, Copy)]
enum MissKind {
    Python,
    Script,
    Rust,
}

struct PendingMiss<'a> {
    path: &'a str,
    disk_path: String,
    signature: Option<FileSignature>,
    kind: MissKind,
}

type CacheUpdate = (FileSignature, FileSignature, bool, Vec<Value>);
type ResolvedMiss<'a> = (&'a str, LoadedSource, Option<CacheUpdate>);

fn file_meta<'a>(path: &str, disk_path: &str, stats: &'a StatMap) -> Option<Cow<'a, std::fs::Metadata>> {
    if stats.contains_key(path) {
        return stats.get(path).and_then(Option::as_ref).map(Cow::Borrowed);
    }
    regular_stat(disk_path).map(Cow::Owned)
}

fn probe_cached_file<'b, T: Clone>(
    path: &'b str,
    seeded: Option<&Vec<T>>,
    codec: &CacheCodec<T>,
    context: &mut CacheContext<'_, 'b>,
) {
    if let Some(imports) = seeded {
        let loaded = (codec.wrap)(SourceFile::lazy(path), imports.clone());
        insert_loaded(&mut context.out, path.to_string(), loaded);
        return;
    }
    let disk_path = read_path(path, context.base);
    let meta = file_meta(path, &disk_path, context.stats);
    let signature = meta.as_deref().map(stat_signature);
    let (hit, _) = context.cache.lookup(path, meta.as_deref(), codec.decode, false);
    match hit {
        Some((true, _)) => insert_loaded(&mut context.out, path.to_string(), LoadedSource::Missing),
        Some((false, imports)) => {
            let loaded = (codec.wrap)(SourceFile::lazy(path), imports);
            insert_loaded(&mut context.out, path.to_string(), loaded);
        }
        None => context.misses.push(PendingMiss {
            path,
            disk_path,
            signature,
            kind: codec.kind,
        }),
    }
}

fn probe_path<'b>(path: &'b str, context: &mut CacheContext<'_, 'b>) {
    if path.ends_with(".py") {
        let seeded = context.seeds.and_then(|seeds| seeds.python.get(path));
        probe_cached_file(path, seeded, &PYTHON_CODEC, context);
        return;
    }
    if !path.ends_with(".rs") {
        let seeded = context.seeds.and_then(|seeds| seeds.scripts.get(path));
        probe_cached_file(path, seeded, &SCRIPT_CODEC, context);
        return;
    }
    if let Some(imports) = context.seeds.and_then(|seeds| seeds.rust.get(path)) {
        let loaded = LoadedSource::Rust(SourceFile::lazy(path), imports.clone());
        insert_loaded(&mut context.out, path.to_string(), loaded);
        return;
    }
    context.misses.push(PendingMiss {
        path,
        disk_path: read_path(path, context.base),
        signature: None,
        kind: MissKind::Rust,
    });
}

fn resolve_cached_miss<'a, T>(miss: PendingMiss<'a>, codec: &CacheCodec<T>) -> ResolvedMiss<'a> {
    let Some((text, read_sig)) = read_with_stat(&miss.disk_path) else {
        return (miss.path, LoadedSource::Missing, None);
    };
    if is_generated(&text) {
        let update = miss.signature.map(|sig| (sig, read_sig, true, Vec::new()));
        return (miss.path, LoadedSource::Missing, update);
    }
    let imports = (codec.extract)(&text);
    let update = miss
        .signature
        .map(|sig| (sig, read_sig, false, (codec.encode)(&imports)));
    (
        miss.path,
        (codec.wrap)(SourceFile::new(miss.path, text), imports),
        update,
    )
}

fn resolve_misses<'a>(misses: Vec<PendingMiss<'a>>) -> Vec<ResolvedMiss<'a>> {
    let run = |miss: PendingMiss<'a>| -> ResolvedMiss<'a> {
        match miss.kind {
            MissKind::Python => resolve_cached_miss(miss, &PYTHON_CODEC),
            MissKind::Script => resolve_cached_miss(miss, &SCRIPT_CODEC),
            MissKind::Rust => (miss.path, load_rust_from_disk(miss.path, &miss.disk_path), None),
        }
    };
    if misses.len() >= PARALLEL_MISS_THRESHOLD {
        misses.into_par_iter().map(run).collect()
    } else {
        misses.into_iter().map(run).collect()
    }
}

fn apply_resolved(resolved: Vec<ResolvedMiss<'_>>, cache: &mut ImportCache, out: &mut GraphSources) {
    for (path, loaded, update) in resolved {
        if let Some((sig, read_sig, generated, encoded)) = update {
            cache.record(path, Some(sig), read_sig, generated, encoded);
        }
        insert_loaded(out, path.to_string(), loaded);
    }
}

pub(super) fn load_cached_sources(
    expanded: &[String],
    cache: &mut ImportCache,
    stats: &StatMap,
    base: Option<&str>,
    seeds: Option<&SeededImports>,
) -> GraphSources {
    let mut context = CacheContext {
        base,
        cache,
        stats,
        seeds,
        out: GraphSources::default(),
        misses: Vec::new(),
    };
    for path in expanded {
        probe_path(path, &mut context);
    }
    if !context.misses.is_empty() {
        apply_resolved(resolve_misses(context.misses), context.cache, &mut context.out);
    }
    context.out
}
