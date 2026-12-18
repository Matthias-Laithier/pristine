use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::hash::BuildHasher;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use bincode::Options;
use rustc_hash::{FxBuildHasher, FxHashMap};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::reports::findings::Finding;

pub const CACHE_DIRECTORY: &str = ".pristine_cache";
pub const STORE_NAME: &str = "outcomes-v1.bin";
pub const STORE_VERSION: u32 = 4;
pub const STORE_LIMIT_IN_BYTES: u64 = 256 * 1024 * 1024;
pub const ENTRY_LIMIT: usize = 200_000;
pub(super) const FACTS_STORE_NAME: &str = "outcomes-facts-v2.bin";
pub(super) const PATH_FINDINGS_STORE_NAME: &str = "path-findings-v1.bin";
const TEMPORARY_SUFFIX: &str = ".tmp";
static TEMPORARY_ID: AtomicU64 = AtomicU64::new(0);

pub fn cache_directory(repository_root: &Path) -> PathBuf {
    cache_directory_with_override(repository_root, std::env::var_os("PRISTINE_CACHE_DIR"))
}

pub fn cache_directory_with_override(root: &Path, configured: Option<OsString>) -> PathBuf {
    configured
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join(CACHE_DIRECTORY))
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct PathFindingsStore {
    pub(super) version: u32,
    pub(super) toolchain_fingerprint: String,
    pub(super) entries: BTreeMap<[u8; 32], Vec<Finding>>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub(super) struct StringArena {
    bytes: String,
    ends: Vec<u32>,
}

impl StringArena {
    pub(super) fn pack(values: Vec<String>) -> Option<Self> {
        let mut arena = Self::default();
        for value in values {
            arena.bytes.push_str(&value);
            arena.ends.push(u32::try_from(arena.bytes.len()).ok()?);
        }
        Some(arena)
    }

    pub(super) fn value(&self, position: u32) -> Option<&str> {
        let index = position as usize;
        let end = *self.ends.get(index)? as usize;
        let start = index.checked_sub(1).map_or(0, |previous| self.ends[previous] as usize);
        self.bytes.get(start..end)
    }
}

#[derive(Default)]
pub(super) struct StringInterner {
    values: Vec<String>,
    index: FxHashMap<u64, u32>,
}

impl StringInterner {
    pub(super) fn into_values(self) -> Vec<String> {
        self.values
    }

    pub(super) fn intern(&mut self, value: &str) -> u32 {
        let key = FxBuildHasher.hash_one(value);
        if let Some(&position) = self.index.get(&key)
            && self.values[position as usize] == value
        {
            return position;
        }
        let position = u32::try_from(self.values.len()).unwrap_or(u32::MAX);
        self.values.push(value.to_string());
        self.index.entry(key).or_insert(position);
        position
    }
}

pub(super) fn codec() -> impl Options {
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .reject_trailing_bytes()
        .with_limit(STORE_LIMIT_IN_BYTES)
}

pub(super) fn read_store<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let metadata = fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > STORE_LIMIT_IN_BYTES {
        return None;
    }
    let payload = fs::read(path).ok()?;
    codec().deserialize(&payload).ok()
}

pub(super) fn write_store(path: &Path, store: &impl Serialize) -> std::io::Result<()> {
    let payload = codec()
        .serialize(store)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    atomic_write(path, &payload)
}

pub(super) fn facts_tier_present(cache_directory: &Path) -> bool {
    fs::metadata(cache_directory.join(FACTS_STORE_NAME))
        .map(|metadata| metadata.is_file() && metadata.len() <= STORE_LIMIT_IN_BYTES)
        .unwrap_or(false)
}

pub(super) fn ensure_gitignore(cache_directory: &Path) -> std::io::Result<()> {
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

pub(super) fn atomic_write(target: &Path, payload: &[u8]) -> std::io::Result<()> {
    let name = format!(
        ".{}.{}.{}{}",
        target.file_name().unwrap_or_default().to_string_lossy(),
        std::process::id(),
        TEMPORARY_ID.fetch_add(1, Ordering::Relaxed),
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
