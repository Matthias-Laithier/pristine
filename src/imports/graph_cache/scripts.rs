use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use super::probes::{ScriptResolutionProbes, verify_script_probes};
use super::types::{CachedFileEdges, LangOutcome, ScriptEdgeCache, flatten_edges, paths_digest, to_cached_edges};
#[cfg(test)]
use super::types::{LanguageResolutionStats, ResolutionMode};
use crate::imports::edges::{ImportEdge, SourceFile};
use crate::imports::script_imports::edges::EdgeResolver;
use crate::imports::script_imports::tsconfig::TsConfigLookup;
use crate::imports::script_imports::tsconfig_loader::TsConfigProbeRecorder;

type ScriptOutcome = LangOutcome<Vec<ImportEdge>, ScriptEdgeCache>;
const PARALLEL_THRESHOLD: usize = 64;

fn digest_script_specs(specs: &[(String, usize)]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(&(specs.len() as u64).to_le_bytes());
    for (specifier, line) in specs {
        hasher.update(&(specifier.len() as u64).to_le_bytes());
        hasher.update(specifier.as_bytes());
        hasher.update(&(*line as u64).to_le_bytes());
    }
    hasher.finalize().into()
}

fn merge_recorders(mut acc: TsConfigProbeRecorder, next: TsConfigProbeRecorder) -> TsConfigProbeRecorder {
    acc.unverifiable |= next.unverifiable;
    acc.resolved_dirs.extend(next.resolved_dirs);
    acc.git_probes.extend(next.git_probes);
    acc.absent_files.extend(next.absent_files);
    acc.config_files.extend(next.config_files);
    acc
}

fn resolve_chunk(
    paths: &[String],
    chunk: &[usize],
    known: &FxHashSet<String>,
    imports: &FxHashMap<String, Vec<(String, usize)>>,
    current: &str,
) -> (Vec<Vec<ImportEdge>>, TsConfigProbeRecorder) {
    let mut resolver = EdgeResolver::new(known, current, TsConfigLookup::with_recorder());
    let resolved = chunk
        .iter()
        .map(|&idx| {
            let path = &paths[idx];
            let specs = imports.get(path).map(Vec::as_slice).unwrap_or(&[]);
            resolver.resolve_file(path, specs)
        })
        .collect();
    let recorder = resolver.lookup.into_recorder().unwrap_or_default();
    (resolved, recorder)
}

fn resolve_subset(
    paths: &[String],
    indices: &[usize],
    imports: &FxHashMap<String, Vec<(String, usize)>>,
    current: &str,
) -> (Vec<Vec<ImportEdge>>, Option<ScriptResolutionProbes>) {
    let known: FxHashSet<String> = paths.iter().cloned().collect();
    if indices.len() < PARALLEL_THRESHOLD {
        let (resolved, recorder) = resolve_chunk(paths, indices, &known, imports, current);
        return (resolved, ScriptResolutionProbes::from_recorder(recorder));
    }
    let chunk_size = indices.len().div_ceil(rayon::current_num_threads().max(1)).max(16);
    let results: Vec<_> = indices
        .par_chunks(chunk_size)
        .map(|chunk| resolve_chunk(paths, chunk, &known, imports, current))
        .collect();
    let mut resolved = Vec::with_capacity(indices.len());
    let mut recorder = TsConfigProbeRecorder::default();
    for (chunk_edges, chunk_recorder) in results {
        resolved.extend(chunk_edges);
        recorder = merge_recorders(recorder, chunk_recorder);
    }
    (resolved, ScriptResolutionProbes::from_recorder(recorder))
}

fn resolve_full_scripts(
    paths: &[String],
    digests: &[[u8; 32]],
    imports: &FxHashMap<String, Vec<(String, usize)>>,
    current: &str,
    paths_hash: [u8; 32],
    had_prev: bool,
) -> ScriptOutcome {
    let indices: Vec<usize> = (0..paths.len()).collect();
    let (resolved, probes) = resolve_subset(paths, &indices, imports, current);
    let files: Vec<CachedFileEdges> = paths
        .iter()
        .zip(digests)
        .zip(resolved)
        .map(|((path, &input_digest), edges)| CachedFileEdges {
            path: path.clone(),
            input_digest,
            edges: to_cached_edges(edges),
        })
        .collect();
    let edges = flatten_edges(&files);
    let cache = probes.map(|probes| ScriptEdgeCache {
        paths_digest: paths_hash,
        probes,
        files,
    });
    let dirty = cache.is_some() || had_prev;
    LangOutcome::fallback(edges, cache, dirty, paths.len())
}

fn resolve_incremental(
    mut prev: ScriptEdgeCache,
    paths: &[String],
    digests: &[[u8; 32]],
    changed: &[usize],
    imports: &FxHashMap<String, Vec<(String, usize)>>,
    current: &str,
) -> ScriptOutcome {
    let (resolved, additional) = resolve_subset(paths, changed, imports, current);
    for (&idx, edges) in changed.iter().zip(resolved) {
        prev.files[idx].input_digest = digests[idx];
        prev.files[idx].edges = to_cached_edges(edges);
    }
    let edges = flatten_edges(&prev.files);
    let cache = additional.and_then(|extra| prev.probes.merge(extra)).map(|probes| {
        prev.probes = probes;
        prev
    });
    LangOutcome {
        edges,
        cache,
        dirty: true,
        #[cfg(test)]
        stats: LanguageResolutionStats {
            mode: ResolutionMode::Incremental,
            reused_peers: paths.len() - changed.len(),
            resolved_files: changed.len(),
        },
    }
}

fn reuse_previous(
    prev: ScriptEdgeCache,
    paths: &[String],
    digests: &[[u8; 32]],
    imports: &FxHashMap<String, Vec<(String, usize)>>,
    current: &str,
) -> ScriptOutcome {
    let changed: Vec<usize> = prev
        .files
        .iter()
        .zip(digests)
        .enumerate()
        .filter_map(|(idx, (entry, digest))| (entry.input_digest != *digest).then_some(idx))
        .collect();
    if changed.is_empty() {
        return LangOutcome::full_hit(flatten_edges(&prev.files), prev, paths.len());
    }
    resolve_incremental(prev, paths, digests, &changed, imports, current)
}

fn matches_previous(prev: &ScriptEdgeCache, paths: &[String], paths_hash: [u8; 32], current: &str) -> bool {
    prev.paths_digest == paths_hash
        && prev.files.len() == paths.len()
        && prev.files.iter().zip(paths).all(|(entry, path)| entry.path == *path)
        && verify_script_probes(&prev.probes, current)
}

pub(super) fn resolve_scripts_cached(
    files: &[SourceFile],
    imports: &FxHashMap<String, Vec<(String, usize)>>,
    current: &str,
    cached: Option<ScriptEdgeCache>,
) -> ScriptOutcome {
    if files.is_empty() {
        return LangOutcome::empty(Vec::new(), cached);
    }
    let had_prev = cached.is_some();
    let mut paths: Vec<String> = files.iter().map(|file| file.path.clone()).collect();
    paths.sort_unstable();
    let paths_hash = paths_digest(&paths);
    let digests: Vec<[u8; 32]> = paths
        .iter()
        .map(|path| digest_script_specs(imports.get(path).map(Vec::as_slice).unwrap_or(&[])))
        .collect();
    if let Some(prev) = cached.filter(|prev| matches_previous(prev, &paths, paths_hash, current)) {
        return reuse_previous(prev, &paths, &digests, imports, current);
    }
    resolve_full_scripts(&paths, &digests, imports, current, paths_hash, had_prev)
}
