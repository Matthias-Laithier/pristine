use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use super::probes::{CargoProbe, PROBE_LIMIT, verify_cargo_probes};
use super::types::{CachedRustFileEdges, LangOutcome, RustEdgeCache, RustEdges, paths_digest, to_cached_edges};
#[cfg(test)]
use super::types::{LanguageResolutionStats, ResolutionMode};
use crate::imports::edges::{ImportEdge, SourceFile};
use crate::imports::rust_imports::{
    ModuleRecord, RustImport, module_index, module_records_with_probes, resolve_record_edges,
};

type RustOutcome = LangOutcome<RustEdges, RustEdgeCache>;
const PARALLEL_THRESHOLD: usize = 64;

fn digest_rust_imports(imports: &[RustImport]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(&(imports.len() as u64).to_le_bytes());
    for item in imports {
        hasher.update(&(item.line as u64).to_le_bytes());
        hasher.update(&(item.path.len() as u64).to_le_bytes());
        hasher.update(item.path.as_bytes());
        hasher.update(&[u8::from(item.is_mod_decl), u8::from(item.in_test)]);
    }
    hasher.finalize().into()
}

fn flatten_rust_edges(files: &[CachedRustFileEdges]) -> RustEdges {
    let use_cap: usize = files.iter().map(|entry| entry.use_edges.len()).sum();
    let mod_cap: usize = files.iter().map(|entry| entry.mod_edges.len()).sum();
    let mut use_edges = Vec::with_capacity(use_cap);
    let mut mod_edges = Vec::with_capacity(mod_cap);
    for entry in files {
        for edge in &entry.use_edges {
            use_edges.push(ImportEdge::new(entry.path.as_str(), edge.target.as_str(), edge.line));
        }
        for edge in &entry.mod_edges {
            mod_edges.push(ImportEdge::new(entry.path.as_str(), edge.target.as_str(), edge.line));
        }
    }
    RustEdges { use_edges, mod_edges }
}

fn to_cargo_probes(raw: Vec<(String, bool)>) -> Option<Vec<CargoProbe>> {
    (raw.len() <= PROBE_LIMIT).then(|| {
        raw.into_iter()
            .map(|(dir, has_cargo_toml)| CargoProbe { dir, has_cargo_toml })
            .collect()
    })
}

fn matches_previous(prev: &RustEdgeCache, paths: &[String], paths_hash: [u8; 32]) -> bool {
    prev.paths_digest == paths_hash
        && prev.files.len() == paths.len()
        && prev.files.iter().zip(paths).all(|(entry, path)| entry.path == *path)
        && verify_cargo_probes(&prev.cargo_probes)
}

fn build_rust_entry(
    record: &ModuleRecord,
    input_digest: [u8; 32],
    imports: &FxHashMap<String, Vec<RustImport>>,
    records: &[ModuleRecord],
    index: &FxHashMap<String, Vec<usize>>,
    paths_set: &FxHashSet<&str>,
) -> CachedRustFileEdges {
    let file_imports = imports.get(&record.path).map(Vec::as_slice).unwrap_or(&[]);
    let (use_edges, mod_edges) = resolve_record_edges(record, file_imports, records, index, paths_set);
    CachedRustFileEdges {
        path: record.path.clone(),
        input_digest,
        use_edges: to_cached_edges(use_edges),
        mod_edges: to_cached_edges(mod_edges),
    }
}

fn resolve_rust_entries(
    records: &[ModuleRecord],
    digests: &[[u8; 32]],
    indices: &[usize],
    imports: &FxHashMap<String, Vec<RustImport>>,
) -> Vec<CachedRustFileEdges> {
    let index = module_index(records);
    let paths_set: FxHashSet<&str> = records.iter().map(|record| record.path.as_str()).collect();
    let build = |&idx: &usize| build_rust_entry(&records[idx], digests[idx], imports, records, &index, &paths_set);
    if indices.len() >= PARALLEL_THRESHOLD {
        indices.par_iter().map(build).collect()
    } else {
        indices.iter().map(build).collect()
    }
}

fn resolve_incremental(
    mut prev: RustEdgeCache,
    files: &[SourceFile],
    digests: &[[u8; 32]],
    changed: &[usize],
    imports: &FxHashMap<String, Vec<RustImport>>,
) -> RustOutcome {
    let (records, _) = module_records_with_probes(files);
    let entries = resolve_rust_entries(&records, digests, changed, imports);
    for (&idx, entry) in changed.iter().zip(entries) {
        prev.files[idx] = entry;
    }
    LangOutcome {
        edges: flatten_rust_edges(&prev.files),
        cache: Some(prev),
        dirty: true,
        #[cfg(test)]
        stats: LanguageResolutionStats {
            mode: ResolutionMode::Incremental,
            reused_peers: records.len() - changed.len(),
            resolved_files: changed.len(),
        },
    }
}

fn reuse_previous(
    prev: RustEdgeCache,
    files: &[SourceFile],
    digests: &[[u8; 32]],
    imports: &FxHashMap<String, Vec<RustImport>>,
) -> RustOutcome {
    let changed: Vec<usize> = prev
        .files
        .iter()
        .zip(digests)
        .enumerate()
        .filter_map(|(idx, (entry, digest))| (entry.input_digest != *digest).then_some(idx))
        .collect();
    if changed.is_empty() {
        let reused = prev.files.len();
        return LangOutcome::full_hit(flatten_rust_edges(&prev.files), prev, reused);
    }
    resolve_incremental(prev, files, digests, &changed, imports)
}

fn resolve_full_rust(
    files: &[SourceFile],
    digests: &[[u8; 32]],
    imports: &FxHashMap<String, Vec<RustImport>>,
    paths_hash: [u8; 32],
    had_prev: bool,
) -> RustOutcome {
    let (records, raw_probes) = module_records_with_probes(files);
    let indices: Vec<usize> = (0..records.len()).collect();
    let cached_files = resolve_rust_entries(&records, digests, &indices, imports);
    let edges = flatten_rust_edges(&cached_files);
    let cache = to_cargo_probes(raw_probes).map(|cargo_probes| RustEdgeCache {
        paths_digest: paths_hash,
        cargo_probes,
        files: cached_files,
    });
    let dirty = cache.is_some() || had_prev;
    LangOutcome::fallback(edges, cache, dirty, records.len())
}

pub(super) fn resolve_rust_cached(
    files: &[SourceFile],
    imports: &FxHashMap<String, Vec<RustImport>>,
    cached: Option<RustEdgeCache>,
) -> RustOutcome {
    let mut paths: Vec<String> = files
        .iter()
        .filter(|file| file.path.ends_with(".rs"))
        .map(|file| file.path.clone())
        .collect();
    if paths.is_empty() {
        let empty = RustEdges {
            use_edges: Vec::new(),
            mod_edges: Vec::new(),
        };
        return LangOutcome::empty(empty, cached);
    }
    let had_prev = cached.is_some();
    paths.sort_unstable();
    let paths_hash = paths_digest(&paths);
    let digests: Vec<[u8; 32]> = paths
        .iter()
        .map(|path| digest_rust_imports(imports.get(path).map(Vec::as_slice).unwrap_or(&[])))
        .collect();
    if let Some(prev) = cached.filter(|prev| matches_previous(prev, &paths, paths_hash)) {
        return reuse_previous(prev, files, &digests, imports);
    }
    resolve_full_rust(files, &digests, imports, paths_hash, had_prev)
}
