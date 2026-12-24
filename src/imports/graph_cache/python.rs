use rayon::prelude::*;
use rustc_hash::FxHashMap;

use super::types::{CachedFileEdges, LangOutcome, PythonEdgeCache, flatten_edges, paths_digest, to_cached_edges};
#[cfg(test)]
use super::types::{LanguageResolutionStats, ResolutionMode};
use crate::imports::edges::{ImportEdge, SourceFile};
use crate::imports::python_imports::{append_module_edges, python_modules};
use crate::imports::python_modules::{ModuleIndex, PythonModule};
use crate::imports::python_statements::PythonImport;

type PythonOutcome = LangOutcome<Vec<ImportEdge>, PythonEdgeCache>;
const PARALLEL_THRESHOLD: usize = 64;

fn digest_python_imports(statements: &[PythonImport]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(&(statements.len() as u64).to_le_bytes());
    for stmt in statements {
        hasher.update(&(stmt.line as u64).to_le_bytes());
        hasher.update(&(stmt.level as u64).to_le_bytes());
        hasher.update(&(stmt.module.len() as u64).to_le_bytes());
        hasher.update(stmt.module.as_bytes());
        hasher.update(&(stmt.names.len() as u64).to_le_bytes());
        for name in &stmt.names {
            hasher.update(&(name.len() as u64).to_le_bytes());
            hasher.update(name.as_bytes());
        }
    }
    hasher.finalize().into()
}

fn digest_python_modules(modules: &[PythonModule]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(&(modules.len() as u64).to_le_bytes());
    for module in modules {
        for field in [&module.path, &module.name, &module.root, &module.directory] {
            hasher.update(&(field.len() as u64).to_le_bytes());
            hasher.update(field.as_bytes());
        }
    }
    hasher.finalize().into()
}

fn all_statements(paths: &[String], imports: &FxHashMap<String, Vec<PythonImport>>) -> Vec<PythonImport> {
    paths.iter().filter_map(|p| imports.get(p)).flatten().cloned().collect()
}

fn resolve_file(
    path: &str,
    by_path: &FxHashMap<&str, &PythonModule>,
    imports: &FxHashMap<String, Vec<PythonImport>>,
    index: &ModuleIndex,
) -> Vec<ImportEdge> {
    let mut edges = Vec::new();
    if let (Some(module), Some(stmts)) = (by_path.get(path), imports.get(path)) {
        append_module_edges(module, stmts, index, &mut edges);
    }
    edges
}

fn build_cached_entry(
    path: &str,
    input_digest: [u8; 32],
    by_path: &FxHashMap<&str, &PythonModule>,
    imports: &FxHashMap<String, Vec<PythonImport>>,
    index: &ModuleIndex,
) -> CachedFileEdges {
    CachedFileEdges {
        path: path.to_string(),
        input_digest,
        edges: to_cached_edges(resolve_file(path, by_path, imports, index)),
    }
}

fn resolve_python_paths(
    paths: &[String],
    digests: &[[u8; 32]],
    indices: &[usize],
    imports: &FxHashMap<String, Vec<PythonImport>>,
    modules: Vec<PythonModule>,
) -> Vec<CachedFileEdges> {
    let index = ModuleIndex::new(modules.clone());
    let by_path: FxHashMap<&str, &PythonModule> = modules.iter().map(|m| (m.path.as_str(), m)).collect();
    let build = |&idx: &usize| build_cached_entry(&paths[idx], digests[idx], &by_path, imports, &index);
    if indices.len() >= PARALLEL_THRESHOLD {
        indices.par_iter().map(build).collect()
    } else {
        indices.iter().map(build).collect()
    }
}

fn resolve_full_with_modules(
    paths: &[String],
    digests: &[[u8; 32]],
    imports: &FxHashMap<String, Vec<PythonImport>>,
    modules: Vec<PythonModule>,
    paths_hash: [u8; 32],
    modules_hash: [u8; 32],
) -> PythonOutcome {
    let indices: Vec<usize> = (0..paths.len()).collect();
    let files = resolve_python_paths(paths, digests, &indices, imports, modules);
    let edges = flatten_edges(&files);
    let cache = PythonEdgeCache {
        paths_digest: paths_hash,
        modules_digest: modules_hash,
        files,
    };
    LangOutcome::fallback(edges, Some(cache), true, paths.len())
}

fn resolve_incremental(
    mut prev: PythonEdgeCache,
    paths: &[String],
    digests: &[[u8; 32]],
    changed: &[usize],
    imports: &FxHashMap<String, Vec<PythonImport>>,
    modules: Vec<PythonModule>,
) -> PythonOutcome {
    let resolved = resolve_python_paths(paths, digests, changed, imports, modules);
    for (&idx, entry) in changed.iter().zip(resolved) {
        prev.files[idx] = entry;
    }
    LangOutcome {
        edges: flatten_edges(&prev.files),
        cache: Some(prev),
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
    prev: PythonEdgeCache,
    paths: &[String],
    digests: &[[u8; 32]],
    imports: &FxHashMap<String, Vec<PythonImport>>,
    paths_hash: [u8; 32],
) -> PythonOutcome {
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
    let modules = python_modules(paths, &all_statements(paths, imports));
    let modules_hash = digest_python_modules(&modules);
    if modules_hash == prev.modules_digest {
        return resolve_incremental(prev, paths, digests, &changed, imports, modules);
    }
    resolve_full_with_modules(paths, digests, imports, modules, paths_hash, modules_hash)
}

fn matches_previous(prev: &PythonEdgeCache, paths: &[String], paths_hash: [u8; 32]) -> bool {
    prev.paths_digest == paths_hash
        && prev.files.len() == paths.len()
        && prev.files.iter().zip(paths).all(|(entry, path)| entry.path == *path)
}

pub(super) fn resolve_python_cached(
    files: &[SourceFile],
    imports: &FxHashMap<String, Vec<PythonImport>>,
    cached: Option<PythonEdgeCache>,
) -> PythonOutcome {
    if files.is_empty() {
        return LangOutcome::empty(Vec::new(), cached);
    }
    let mut paths: Vec<String> = files.iter().map(|file| file.path.clone()).collect();
    paths.sort_unstable();
    let paths_hash = paths_digest(&paths);
    let digests: Vec<[u8; 32]> = paths
        .iter()
        .map(|path| digest_python_imports(imports.get(path).map(Vec::as_slice).unwrap_or(&[])))
        .collect();
    if let Some(prev) = cached.filter(|prev| matches_previous(prev, &paths, paths_hash)) {
        return reuse_previous(prev, &paths, &digests, imports, paths_hash);
    }
    let modules = python_modules(&paths, &all_statements(&paths, imports));
    let modules_hash = digest_python_modules(&modules);
    resolve_full_with_modules(&paths, &digests, imports, modules, paths_hash, modules_hash)
}
