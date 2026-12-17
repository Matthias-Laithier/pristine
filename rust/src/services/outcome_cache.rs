use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use bincode::Options;
use serde::{Deserialize, Serialize};

use crate::reports::outcomes::Outcome;

pub const CACHE_DIRECTORY: &str = ".pristine_cache";
pub const STORE_NAME: &str = "outcomes-v1.bin";
pub const STORE_VERSION: u32 = 1;
pub const STORE_LIMIT_IN_BYTES: u64 = 256 * 1024 * 1024;
pub const ENTRY_LIMIT: usize = 200_000;
const TEMPORARY_SUFFIX: &str = ".tmp";
static TEMPORARY_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatSignature {
    pub dev: u64,
    pub ino: u64,
    pub size: u64,
    pub mtime_ns: i128,
    pub ctime_ns: i128,
}

#[cfg(unix)]
impl StatSignature {
    fn from_metadata(metadata: &fs::Metadata) -> Self {
        use std::os::unix::fs::MetadataExt;
        Self {
            dev: metadata.dev(),
            ino: metadata.ino(),
            size: metadata.size(),
            mtime_ns: metadata.mtime() as i128 * 1_000_000_000 + metadata.mtime_nsec() as i128,
            ctime_ns: metadata.ctime() as i128 * 1_000_000_000 + metadata.ctime_nsec() as i128,
        }
    }
}

#[cfg(not(unix))]
impl StatSignature {
    fn from_metadata(metadata: &fs::Metadata) -> Self {
        let modified = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|duration| duration.as_nanos() as i128)
            .unwrap_or_default();
        Self {
            dev: 0,
            ino: 0,
            size: metadata.len(),
            mtime_ns: modified,
            ctime_ns: modified,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheKey {
    pub path: String,
    pub signature: StatSignature,
    pub content_hash: [u8; 32],
    pub toolchain_fingerprint: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheEntry {
    pub key: CacheKey,
    pub outcome: Outcome,
}

#[derive(Debug, Serialize, Deserialize)]
struct CacheStore {
    version: u32,
    toolchain_fingerprint: String,
    entries: BTreeMap<String, CacheEntry>,
}

#[derive(Debug, Serialize, Deserialize)]
struct PathFindingsStore {
    version: u32,
    toolchain_fingerprint: String,
    entries: BTreeMap<[u8; 32], Vec<crate::reports::findings::Finding>>,
}

#[derive(Serialize)]
struct CacheStoreRef<'a> {
    version: u32,
    toolchain_fingerprint: &'a str,
    entries: &'a BTreeMap<String, CacheEntry>,
}

fn codec() -> impl Options {
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .reject_trailing_bytes()
        .with_limit(STORE_LIMIT_IN_BYTES)
}

fn cache_directory_with_override(root: &Path, configured: Option<OsString>) -> PathBuf {
    configured
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join(CACHE_DIRECTORY))
}

pub fn cache_directory(repository_root: &Path) -> PathBuf {
    cache_directory_with_override(repository_root, std::env::var_os("PRISTINE_CACHE_DIR"))
}

pub fn binary_toolchain_fingerprint() -> String {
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
        if let Ok(meta) = fs::metadata(&path) {
            let sig = StatSignature::from_metadata(&meta);
            hasher.update(&sig.dev.to_le_bytes());
            hasher.update(&sig.ino.to_le_bytes());
            hasher.update(&sig.size.to_le_bytes());
            hasher.update(&sig.mtime_ns.to_le_bytes());
            hasher.update(&sig.ctime_ns.to_le_bytes());
        }
    }
    hasher.finalize().to_hex().to_string()
}

#[derive(Debug)]
pub struct OutcomeCache {
    repository_root: PathBuf,
    cache_directory: PathBuf,
    toolchain_fingerprint: String,
    entries: BTreeMap<String, CacheEntry>,
    dirty: bool,
}

impl OutcomeCache {
    pub fn open(repository_root: impl Into<PathBuf>) -> Self {
        let repository_root = repository_root.into();
        let cache_directory = cache_directory(&repository_root);
        Self::with_fingerprint(repository_root, cache_directory, binary_toolchain_fingerprint())
    }

    pub fn with_fingerprint(
        repository_root: impl Into<PathBuf>,
        cache_directory: impl Into<PathBuf>,
        toolchain_fingerprint: impl Into<String>,
    ) -> Self {
        let repository_root = repository_root.into();
        let cache_directory = cache_directory.into();
        let toolchain_fingerprint = toolchain_fingerprint.into();
        let entries = Self::read_entries(&cache_directory, &toolchain_fingerprint).unwrap_or_default();
        Self {
            repository_root,
            cache_directory,
            toolchain_fingerprint,
            entries,
            dirty: false,
        }
    }

    fn store_path(&self) -> PathBuf {
        self.cache_directory.join(STORE_NAME)
    }

    fn read_entries(cache_directory: &Path, toolchain_fingerprint: &str) -> Option<BTreeMap<String, CacheEntry>> {
        let path = cache_directory.join(STORE_NAME);
        let metadata = fs::metadata(path).ok()?;
        if !metadata.is_file() || metadata.len() > STORE_LIMIT_IN_BYTES {
            return None;
        }
        let payload = fs::read(cache_directory.join(STORE_NAME)).ok()?;
        let store: CacheStore = codec().deserialize(&payload).ok()?;
        if store.version != STORE_VERSION
            || store.toolchain_fingerprint != toolchain_fingerprint
            || store.entries.len() > ENTRY_LIMIT
            || store.entries.iter().any(|(path, entry)| {
                entry.key.path != *path || entry.key.toolchain_fingerprint != toolchain_fingerprint
            })
        {
            return None;
        }
        Some(store.entries)
    }

    fn file_key(&self, relative_path: &str) -> Option<CacheKey> {
        let relative = Path::new(relative_path);
        if relative_path.is_empty()
            || relative.is_absolute()
            || relative.components().any(|component| {
                matches!(
                    component,
                    Component::ParentDir | Component::RootDir | Component::Prefix(_)
                )
            })
        {
            return None;
        }
        let mut file = fs::File::open(self.repository_root.join(relative)).ok()?;
        let before = file.metadata().ok()?;
        if !before.is_file() {
            return None;
        }
        let mut hasher = blake3::Hasher::new();
        let mut buffer = [0u8; 65_536];
        loop {
            match file.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => {
                    hasher.update(&buffer[..count]);
                }
                Err(_) => return None,
            }
        }
        let after = file.metadata().ok()?;
        let signature = StatSignature::from_metadata(&before);
        if signature != StatSignature::from_metadata(&after) {
            return None;
        }
        Some(CacheKey {
            path: relative_path.to_string(),
            signature,
            content_hash: hasher.finalize().into(),
            toolchain_fingerprint: self.toolchain_fingerprint.clone(),
        })
    }

    pub fn lookup(&self, relative_path: &str) -> Option<Outcome> {
        let key = self.file_key(relative_path)?;
        self.entries
            .get(relative_path)
            .filter(|entry| entry.key == key)
            .map(|entry| entry.outcome.clone())
    }

    /// Stat-only fast-path lookup: validates (dev, ino, size, mtime_ns, ctime_ns) without re-reading file bytes.
    pub fn lookup_fast(&self, relative_path: &str) -> Option<Outcome> {
        let entry = self.entries.get(relative_path)?;
        let relative = Path::new(relative_path);
        if relative_path.is_empty()
            || relative.is_absolute()
            || relative.components().any(|component| {
                matches!(
                    component,
                    Component::ParentDir | Component::RootDir | Component::Prefix(_)
                )
            })
        {
            return None;
        }
        let meta = fs::metadata(self.repository_root.join(relative)).ok()?;
        if !meta.is_file() {
            return None;
        }
        let sig = StatSignature::from_metadata(&meta);
        if entry.key.signature == sig && entry.key.toolchain_fingerprint == self.toolchain_fingerprint {
            Some(entry.outcome.clone())
        } else {
            None
        }
    }

    /// Fast insert when we already have file bytes and stat metadata in memory (avoids re-opening the file).
    pub fn insert_with_bytes(&mut self, relative_path: &str, bytes: &[u8], outcome: Outcome) -> bool {
        if matches!(&outcome, Outcome::Unchecked(_)) {
            return false;
        }
        let relative = Path::new(relative_path);
        if relative_path.is_empty()
            || relative.is_absolute()
            || relative.components().any(|component| {
                matches!(
                    component,
                    Component::ParentDir | Component::RootDir | Component::Prefix(_)
                )
            })
        {
            return false;
        }
        let Ok(meta) = fs::metadata(self.repository_root.join(relative)) else {
            return false;
        };
        if !meta.is_file() {
            return false;
        }
        let key = CacheKey {
            path: relative_path.to_string(),
            signature: StatSignature::from_metadata(&meta),
            content_hash: blake3::hash(bytes).into(),
            toolchain_fingerprint: self.toolchain_fingerprint.clone(),
        };
        if !self.entries.contains_key(relative_path) && self.entries.len() >= ENTRY_LIMIT {
            if let Some(evicted) = self.entries.keys().next().cloned() {
                self.entries.remove(&evicted);
            }
        }
        self.entries
            .insert(relative_path.to_string(), CacheEntry { key, outcome });
        self.dirty = true;
        true
    }

    pub fn path_findings_lookup(&self, snapshot_key: &[u8; 32]) -> Option<Vec<crate::reports::findings::Finding>> {
        let path = self.cache_directory.join("path-findings-v1.bin");
        let meta = fs::metadata(&path).ok()?;
        if !meta.is_file() || meta.len() > STORE_LIMIT_IN_BYTES {
            return None;
        }
        let payload = fs::read(&path).ok()?;
        let store: PathFindingsStore = codec().deserialize(&payload).ok()?;
        if store.version != STORE_VERSION || store.toolchain_fingerprint != self.toolchain_fingerprint {
            return None;
        }
        store.entries.get(snapshot_key).cloned()
    }

    pub fn path_findings_save(&self, snapshot_key: [u8; 32], findings: Vec<crate::reports::findings::Finding>) -> bool {
        let path = self.cache_directory.join("path-findings-v1.bin");
        let mut entries = fs::read(&path)
            .ok()
            .and_then(|p| codec().deserialize::<PathFindingsStore>(&p).ok())
            .filter(|s| s.version == STORE_VERSION && s.toolchain_fingerprint == self.toolchain_fingerprint)
            .map(|s| s.entries)
            .unwrap_or_default();
        if entries.len() >= 64 {
            if let Some(first) = entries.keys().next().copied() {
                entries.remove(&first);
            }
        }
        entries.insert(snapshot_key, findings);
        let store = PathFindingsStore {
            version: STORE_VERSION,
            toolchain_fingerprint: self.toolchain_fingerprint.clone(),
            entries,
        };
        let result = (|| {
            fs::create_dir_all(&self.cache_directory)?;
            ensure_gitignore(&self.cache_directory)?;
            let payload = codec()
                .serialize(&store)
                .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
            atomic_write(&path, &payload)
        })();
        result.is_ok()
    }

    pub fn path_snapshot_key(&self, files: &[String], only: &[String]) -> [u8; 32] {
        let mut hasher = blake3::Hasher::new();
        hasher.update(b"path-snapshot-v1\0");
        hasher.update(self.toolchain_fingerprint.as_bytes());
        hasher.update(b"\0only\0");
        for sel in only {
            hasher.update(sel.as_bytes());
            hasher.update(b"\0");
        }
        hasher.update(b"\0cfg\0");
        for cfg in [
            "pristine.toml",
            "pyproject.toml",
            "package.json",
            "tsconfig.json",
            "Makefile",
            ".git/HEAD",
            ".git/index",
        ] {
            hasher.update(cfg.as_bytes());
            if let Ok(meta) = fs::metadata(self.repository_root.join(cfg)) {
                let sig = StatSignature::from_metadata(&meta);
                hasher.update(&sig.dev.to_le_bytes());
                hasher.update(&sig.ino.to_le_bytes());
                hasher.update(&sig.size.to_le_bytes());
                hasher.update(&sig.mtime_ns.to_le_bytes());
                hasher.update(&sig.ctime_ns.to_le_bytes());
            } else {
                hasher.update(b"!");
            }
        }
        let mut dirs: std::collections::BTreeSet<&Path> = std::collections::BTreeSet::new();
        dirs.insert(&self.repository_root);
        let tests_dir = self.repository_root.join("tests");
        if tests_dir.is_dir() {
            dirs.insert(&tests_dir);
        }
        hasher.update(b"\0cwd\0");
        if let Ok(cwd) = std::env::current_dir() {
            hasher.update(cwd.to_string_lossy().as_bytes());
        }
        hasher.update(b"\0files\0");
        for file in files {
            hasher.update(file.as_bytes());
            hasher.update(b"\0");
            let p = Path::new(file);
            if let Some(parent) = p.parent() {
                if !parent.as_os_str().is_empty() {
                    dirs.insert(parent);
                }
            }
            if let Ok(meta) = fs::metadata(file) {
                let sig = StatSignature::from_metadata(&meta);
                hasher.update(&sig.dev.to_le_bytes());
                hasher.update(&sig.ino.to_le_bytes());
                hasher.update(&sig.size.to_le_bytes());
                hasher.update(&sig.mtime_ns.to_le_bytes());
                hasher.update(&sig.ctime_ns.to_le_bytes());
            } else {
                hasher.update(b"!");
            }
        }
        hasher.update(b"\0dirs\0");
        for dir in dirs {
            hasher.update(dir.to_string_lossy().as_bytes());
            if let Ok(meta) = fs::metadata(dir) {
                let sig = StatSignature::from_metadata(&meta);
                hasher.update(&sig.mtime_ns.to_le_bytes());
                hasher.update(&sig.ctime_ns.to_le_bytes());
            }
        }
        hasher.finalize().into()
    }

    pub fn insert(&mut self, relative_path: &str, outcome: Outcome) -> bool {
        if matches!(&outcome, Outcome::Unchecked(_)) {
            return false;
        }
        let Some(key) = self.file_key(relative_path) else {
            return false;
        };
        if !self.entries.contains_key(relative_path) && self.entries.len() >= ENTRY_LIMIT {
            if let Some(evicted) = self.entries.keys().next().cloned() {
                self.entries.remove(&evicted);
            }
        }
        self.entries
            .insert(relative_path.to_string(), CacheEntry { key, outcome });
        self.dirty = true;
        true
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

    pub fn save(&mut self) -> bool {
        if !self.dirty {
            return true;
        }
        let result = (|| {
            fs::create_dir_all(&self.cache_directory)?;
            ensure_gitignore(&self.cache_directory)?;
            let store = CacheStoreRef {
                version: STORE_VERSION,
                toolchain_fingerprint: &self.toolchain_fingerprint,
                entries: &self.entries,
            };
            let payload = codec()
                .serialize(&store)
                .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
            atomic_write(&self.store_path(), &payload)
        })();
        if result.is_ok() {
            self.dirty = false;
        }
        result.is_ok()
    }
}

fn ensure_gitignore(cache_directory: &Path) -> std::io::Result<()> {
    let path = cache_directory.join(".gitignore");
    if fs::read(&path).map(|payload| payload == b"*\n").unwrap_or(false) {
        return Ok(());
    }
    atomic_write(&path, b"*\n")
}

#[cfg(unix)]
fn temporary_file(path: &Path) -> std::io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)
}

#[cfg(not(unix))]
fn temporary_file(path: &Path) -> std::io::Result<fs::File> {
    OpenOptions::new().write(true).create_new(true).open(path)
}

fn atomic_write(target: &Path, payload: &[u8]) -> std::io::Result<()> {
    let identifier = TEMPORARY_ID.fetch_add(1, Ordering::Relaxed);
    let name = format!(
        ".{}.{}.{}{}",
        target.file_name().unwrap_or_default().to_string_lossy(),
        std::process::id(),
        identifier,
        TEMPORARY_SUFFIX
    );
    let temporary = target.with_file_name(name);
    let result = (|| {
        let mut file = temporary_file(&temporary)?;
        file.write_all(payload)?;
        drop(file);
        fs::rename(&temporary, target)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[cfg(test)]
mod tests;
