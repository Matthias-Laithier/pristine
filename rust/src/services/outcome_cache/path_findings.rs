use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use rustc_hash::FxHashMap;

use crate::files::paths::{FileStat, with_discovered_file_stats};
use crate::reports::findings::Finding;

use super::OutcomeCache;
use super::PARALLEL_MINIMUM;
use super::entries::StatSignature;
use super::stats::{hash_stat, hash_timestamps, stat_signature, stat_signatures};
use super::store::{
    PATH_FINDINGS_STORE_NAME, PathFindingsStore, STORE_VERSION, ensure_gitignore, read_store, write_store,
};

const CONFIG_FILES: &[&str] = &[
    "pristine.toml",
    "pyproject.toml",
    "package.json",
    "tsconfig.json",
    "Makefile",
    ".git/HEAD",
    ".git/index",
];
const SNAPSHOT_VERSION: &[u8] = b"path-snapshot-v1\0";
const KEPT_SNAPSHOTS: usize = 64;

impl OutcomeCache {
    pub fn path_findings_lookup(&self, snapshot_key: &[u8; 32]) -> Option<Vec<Finding>> {
        let store: PathFindingsStore = read_store(&self.cache_directory.join(PATH_FINDINGS_STORE_NAME))?;
        if store.version != STORE_VERSION || store.toolchain_fingerprint != self.toolchain_fingerprint {
            return None;
        }
        store.entries.get(snapshot_key).cloned()
    }

    pub fn path_findings_save(&self, snapshot_key: [u8; 32], findings: Vec<Finding>) -> bool {
        let mut entries = self.stored_findings();
        if entries.len() >= KEPT_SNAPSHOTS
            && let Some(first) = entries.keys().next().copied()
        {
            entries.remove(&first);
        }
        entries.insert(snapshot_key, findings);
        self.write_path_findings(entries)
    }

    pub fn path_snapshot_key(&self, files: &[String], only: &[String]) -> [u8; 32] {
        with_discovered_file_stats(|cached_stats| self.snapshot_hash(files, only, cached_stats))
    }

    fn snapshot_hash(
        &self,
        files: &[String],
        only: &[String],
        cached_stats: Option<&FxHashMap<String, FileStat>>,
    ) -> [u8; 32] {
        let cwd = std::env::current_dir().ok();
        let base = self.stat_base();
        let mut hasher = blake3::Hasher::new();
        hasher.update(SNAPSHOT_VERSION);
        hasher.update(self.toolchain_fingerprint.as_bytes());
        hash_selection(&mut hasher, only, &self.repository_root, base, cached_stats);
        hasher.update(b"\0cwd\0");
        if let Some(cwd) = cwd {
            hasher.update(cwd.to_string_lossy().as_bytes());
        }
        hash_files(&mut hasher, files, base, cached_stats);
        hash_directories(&mut hasher, files, &self.repository_root, base, cached_stats);
        hasher.finalize().into()
    }

    fn stored_findings(&self) -> BTreeMap<[u8; 32], Vec<Finding>> {
        let store: Option<PathFindingsStore> = read_store(&self.cache_directory.join(PATH_FINDINGS_STORE_NAME));
        store
            .filter(|store| store.version == STORE_VERSION && store.toolchain_fingerprint == self.toolchain_fingerprint)
            .map(|store| store.entries)
            .unwrap_or_default()
    }

    fn write_path_findings(&self, entries: BTreeMap<[u8; 32], Vec<Finding>>) -> bool {
        let store = PathFindingsStore {
            version: STORE_VERSION,
            toolchain_fingerprint: self.toolchain_fingerprint.clone(),
            entries,
        };
        let prepared = fs::create_dir_all(&self.cache_directory).and_then(|()| ensure_gitignore(&self.cache_directory));
        prepared.is_ok() && write_store(&self.cache_directory.join(PATH_FINDINGS_STORE_NAME), &store).is_ok()
    }
}

fn hash_selection(
    hasher: &mut blake3::Hasher,
    only: &[String],
    root: &Path,
    base: &Path,
    cached_stats: Option<&FxHashMap<String, FileStat>>,
) {
    hasher.update(b"\0only\0");
    for selector in only {
        hasher.update(selector.as_bytes());
        hasher.update(b"\0");
    }
    hasher.update(b"\0cfg\0");
    for config in CONFIG_FILES {
        hasher.update(config.as_bytes());
        write_stat(hasher, stat_signature(&root.join(config), base, cached_stats));
    }
}

fn hash_files(
    hasher: &mut blake3::Hasher,
    files: &[String],
    base: &Path,
    cached_stats: Option<&FxHashMap<String, FileStat>>,
) {
    hasher.update(b"\0files\0");
    let parallel = files.len() >= PARALLEL_MINIMUM;
    for (file, signature) in files.iter().zip(stat_signatures(files, parallel, base, cached_stats)) {
        hasher.update(file.as_bytes());
        hasher.update(b"\0");
        write_stat(hasher, signature);
    }
}

fn hash_directories(
    hasher: &mut blake3::Hasher,
    files: &[String],
    root: &Path,
    base: &Path,
    cached_stats: Option<&FxHashMap<String, FileStat>>,
) {
    hasher.update(b"\0dirs\0");
    let tests = root.join("tests");
    let mut dirs: BTreeSet<&Path> = BTreeSet::new();
    dirs.insert(root);
    if tests.is_dir() {
        dirs.insert(&tests);
    }
    for file in files {
        if let Some(parent) = Path::new(file).parent()
            && !parent.as_os_str().is_empty()
        {
            dirs.insert(parent);
        }
    }
    let paths: Vec<&Path> = dirs.iter().copied().collect();
    let parallel = paths.len() >= PARALLEL_MINIMUM;
    for (dir, signature) in paths.iter().zip(stat_signatures(&paths, parallel, base, cached_stats)) {
        hasher.update(dir.to_string_lossy().as_bytes());
        if let Some(signature) = signature {
            hash_timestamps(hasher, signature);
        }
    }
}

fn write_stat(hasher: &mut blake3::Hasher, signature: Option<StatSignature>) {
    match signature {
        Some(signature) => hash_stat(hasher, signature),
        None => {
            hasher.update(b"!");
        }
    }
}
