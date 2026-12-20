mod probes;
mod python;
mod rust_lang;
mod scripts;
mod store;
mod types;

#[cfg(test)]
mod tests;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use rustc_hash::FxHashMap;

use self::python::resolve_python_cached;
use self::rust_lang::resolve_rust_cached;
use self::scripts::resolve_scripts_cached;
use self::store::{DirtySlots, partitioned_store_path, read_store_with_sig, write_store};
use self::types::GraphEdgeStore;
use crate::imports::edges::{FileSignature, ImportEdge, SourceFile, cwd_realpath};
use crate::imports::python_statements::PythonImport;
use crate::imports::rust_imports::RustImport;
use crate::services::outcome_cache::{binary_toolchain_fingerprint, cache_directory};

pub use self::types::{EDGE_LIMIT, ENTRY_LIMIT, STORE_LIMIT_IN_BYTES, STORE_VERSION};
#[cfg(test)]
pub use self::types::{LanguageResolutionStats, ResolutionMode, ResolutionStats};

static SESSION_CACHE_ROOTS: OnceLock<Mutex<FxHashMap<usize, PathBuf>>> = OnceLock::new();

fn cache_roots() -> MutexGuard<'static, FxHashMap<usize, PathBuf>> {
    SESSION_CACHE_ROOTS
        .get_or_init(|| Mutex::new(FxHashMap::default()))
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn set_session_cache_root(session: usize, root: &Path) {
    cache_roots().insert(session, root.to_path_buf());
}

pub(crate) fn get_session_cache_root(session: usize) -> Option<PathBuf> {
    cache_roots().get(&session).cloned()
}

pub(crate) fn prune_session_cache_roots(retain_from: usize) {
    cache_roots().retain(|session, _| *session >= retain_from);
}

pub struct GraphEdgeCache {
    cache_directory: PathBuf,
    store_path: PathBuf,
    store: GraphEdgeStore,
    opened_sig: Option<FileSignature>,
}

pub struct ResolvedGraphEdges {
    pub edges: Vec<ImportEdge>,
    pub rust_mod_edges: Vec<ImportEdge>,
    #[cfg(test)]
    pub stats: ResolutionStats,
}

impl ResolvedGraphEdges {
    pub(crate) fn into_graph(
        self,
        sources: FxHashMap<String, SourceFile>,
    ) -> crate::imports::repository::session::ImportGraph {
        crate::imports::repository::session::ImportGraph {
            sources,
            edges: self.edges,
            rust_mod_edges: self.rust_mod_edges,
        }
    }
}

fn combine_edges(mut py: Vec<ImportEdge>, sc: Vec<ImportEdge>, rs_use: Vec<ImportEdge>) -> Vec<ImportEdge> {
    py.extend(sc);
    py.extend(rs_use);
    py
}

impl GraphEdgeCache {
    pub fn open(cache_root: &Path, base: &str) -> Self {
        let directory = cache_directory(cache_root);
        let cwd = cwd_realpath();
        Self::open_in(directory, cache_root, base, &cwd, binary_toolchain_fingerprint())
    }

    pub(crate) fn open_at(cache_root: &Path, base: Option<&str>) -> Self {
        let cwd = cwd_realpath();
        let base_dir = base.unwrap_or(&cwd);
        Self::open_in(
            cache_directory(cache_root),
            cache_root,
            base_dir,
            &cwd,
            binary_toolchain_fingerprint(),
        )
    }

    pub fn open_in(
        cache_directory: PathBuf,
        target_root: &Path,
        base: &str,
        cwd: &str,
        toolchain_fingerprint: impl Into<String>,
    ) -> Self {
        let fingerprint = toolchain_fingerprint.into();
        let canonical_root = fs::canonicalize(target_root).unwrap_or_else(|_| target_root.to_path_buf());
        let store_path = partitioned_store_path(&cache_directory, base, cwd, &canonical_root);
        let (store, opened_sig) = match read_store_with_sig(&store_path, &fingerprint, base, cwd) {
            Some((store, sig)) => (store, Some(sig)),
            None => (
                GraphEdgeStore::empty(fingerprint, base.to_string(), cwd.to_string()),
                None,
            ),
        };
        Self {
            cache_directory,
            store_path,
            store,
            opened_sig,
        }
    }

    pub fn store_path(&self) -> &Path {
        &self.store_path
    }

    fn save_dirty(&mut self, dirty: &DirtySlots) -> bool {
        let dir = &self.cache_directory;
        let path = &self.store_path;
        dirty.any() && write_store(dir, path, &self.store, dirty, &mut self.opened_sig).is_ok()
    }

    fn finalize_resolved(
        &mut self,
        py: self::types::LangOutcome<Vec<ImportEdge>, self::types::PythonEdgeCache>,
        sc: self::types::LangOutcome<Vec<ImportEdge>, self::types::ScriptEdgeCache>,
        rs: self::types::LangOutcome<self::types::RustEdges, self::types::RustEdgeCache>,
    ) -> ResolvedGraphEdges {
        self.store.python = py.cache;
        self.store.scripts = sc.cache;
        self.store.rust = rs.cache;
        let dirty = DirtySlots {
            python: py.dirty,
            scripts: sc.dirty,
            rust: rs.dirty,
        };
        #[allow(unused_variables)]
        let saved = self.save_dirty(&dirty);
        ResolvedGraphEdges {
            edges: combine_edges(py.edges, sc.edges, rs.edges.use_edges),
            rust_mod_edges: rs.edges.mod_edges,
            #[cfg(test)]
            stats: ResolutionStats {
                python: py.stats,
                scripts: sc.stats,
                rust: rs.stats,
                saved,
            },
        }
    }

    pub fn resolve_all(
        &mut self,
        python_files: &[SourceFile],
        python: &FxHashMap<String, Vec<PythonImport>>,
        script_files: &[SourceFile],
        scripts: &FxHashMap<String, Vec<(String, usize)>>,
        rust_files: &[SourceFile],
        rust: &FxHashMap<String, Vec<RustImport>>,
    ) -> ResolvedGraphEdges {
        let (py_prev, sc_prev, rs_prev) = (
            self.store.python.take(),
            self.store.scripts.take(),
            self.store.rust.take(),
        );
        let (py, (sc, rs)) = rayon::join(
            || resolve_python_cached(python_files, python, py_prev),
            || {
                rayon::join(
                    || resolve_scripts_cached(script_files, scripts, &self.store.cwd, sc_prev),
                    || resolve_rust_cached(rust_files, rust, rs_prev),
                )
            },
        );
        self.finalize_resolved(py, sc, rs)
    }
}
