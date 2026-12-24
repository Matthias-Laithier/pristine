mod compact;
mod entries;
mod facts;
mod hashing;
mod insertion;
mod locations;
mod lookup;
mod persistence;
mod stats;
mod store;

#[cfg(test)]
mod contract_tests;

#[cfg(test)]
mod cross_cwd_tests;

#[cfg(test)]
mod delta_corrupt_tests;

#[cfg(test)]
mod delta_edge_tests;

#[cfg(test)]
mod delta_tests;

#[cfg(test)]
mod directory_tests;

#[cfg(test)]
mod sidecar_tests;

#[cfg(test)]
mod stat_tests;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod two_tier_tests;

pub use entries::{CacheEntry, CacheKey, CheckedFacts, FactsMap, LightOutcome, StatSignature};
pub use locations::{
    CACHE_DIRECTORY, cache_directory, cache_directory_with_override, target_root_for_paths,
    target_root_for_paths_with_override,
};
pub use store::{ENTRY_LIMIT, STORE_LIMIT_IN_BYTES, STORE_VERSION};

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use rustc_hash::{FxHashMap, FxHashSet};

use self::locations::partitioned_store_name;
use self::stats::resolve_path;
use self::store::StoreState;

#[derive(Debug)]
pub struct OutcomeCache {
    base_directory: PathBuf,
    cache_directory: PathBuf,
    store_path: PathBuf,
    toolchain_fingerprint: String,
    store_state: StoreState,
    entries: FxHashMap<String, CacheEntry>,
    facts: FactsMap,
    base_facts: OnceLock<Option<FactsMap>>,
    facts_loaded: bool,
    dirty_keys: FxHashSet<String>,
    dirty: bool,
}

impl OutcomeCache {
    pub fn open(target_root: impl Into<PathBuf>) -> Self {
        let target_root = target_root.into();
        let directory = cache_directory(&target_root);
        let cwd = std::env::current_dir().unwrap_or_else(|_| target_root.clone());
        Self::assemble(target_root, cwd, directory, binary_toolchain_fingerprint())
    }

    pub fn with_fingerprint(
        target_root: impl Into<PathBuf>,
        cache_directory: impl Into<PathBuf>,
        toolchain_fingerprint: impl Into<String>,
    ) -> Self {
        let target_root = target_root.into();
        let cwd = std::env::current_dir().unwrap_or_else(|_| target_root.clone());
        Self::assemble(target_root, cwd, cache_directory.into(), toolchain_fingerprint)
    }

    #[cfg(test)]
    pub(crate) fn with_cwd_and_fingerprint(
        target_root: impl Into<PathBuf>,
        cwd: impl Into<PathBuf>,
        cache_directory: impl Into<PathBuf>,
        toolchain_fingerprint: impl Into<String>,
    ) -> Self {
        Self::assemble(
            target_root.into(),
            cwd.into(),
            cache_directory.into(),
            toolchain_fingerprint,
        )
    }

    fn assemble(
        target_root: PathBuf,
        cwd: PathBuf,
        cache_directory: PathBuf,
        toolchain_fingerprint: impl Into<String>,
    ) -> Self {
        let toolchain_fingerprint = toolchain_fingerprint.into();
        let canonical_root = fs::canonicalize(&target_root).unwrap_or(target_root);
        let canonical_cwd = fs::canonicalize(&cwd).unwrap_or(cwd);
        let store_path = cache_directory.join(partitioned_store_name(&canonical_cwd, &canonical_root));
        let (entries, facts, store_state) = match compact::read_entries(&store_path, &toolchain_fingerprint) {
            Some(loaded) => loaded.into_parts(),
            None => (Default::default(), Default::default(), StoreState::default()),
        };
        let facts_loaded = store_state.base_generation.is_none();
        Self {
            base_directory: canonical_cwd,
            cache_directory,
            store_path,
            toolchain_fingerprint,
            store_state,
            entries,
            facts,
            base_facts: OnceLock::new(),
            facts_loaded,
            dirty_keys: FxHashSet::default(),
            dirty: false,
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn cache_directory(&self) -> &Path {
        &self.cache_directory
    }

    pub fn store_path(&self) -> &Path {
        &self.store_path
    }

    pub(super) fn resolve_path(&self, path: &str) -> PathBuf {
        resolve_path(&self.base_directory, path)
    }

    pub(crate) fn now_ns() -> i64 {
        store::current_time_ns()
    }
}

pub fn binary_toolchain_fingerprint() -> String {
    static FINGERPRINT: OnceLock<String> = OnceLock::new();
    FINGERPRINT.get_or_init(compute_binary_toolchain_fingerprint).clone()
}

fn compute_binary_toolchain_fingerprint() -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"pristine-outcome-cache-v1\0");
    hasher.update(env!("CARGO_PKG_NAME").as_bytes());
    hasher.update(b"\0");
    hasher.update(env!("CARGO_PKG_VERSION").as_bytes());
    hasher.update(b"\0");
    hasher.update(std::env::consts::OS.as_bytes());
    hasher.update(b"\0");
    hasher.update(std::env::consts::ARCH.as_bytes());
    if let Ok(path) = std::env::current_exe() {
        hasher.update(b"\0binary\0");
        hasher.update(path.to_string_lossy().as_bytes());
        if let Ok(metadata) = fs::metadata(&path) {
            hashing::hash_stat(&mut hasher, StatSignature::from_metadata(&metadata));
        }
    }
    hasher.finalize().to_hex().to_string()
}
