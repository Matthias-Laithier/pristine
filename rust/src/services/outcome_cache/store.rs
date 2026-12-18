use std::fs::{self, OpenOptions};
use std::hash::BuildHasher;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use bincode::Options;
use rustc_hash::{FxBuildHasher, FxHashMap};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

pub const STORE_VERSION: u32 = 7;
pub const STORE_LIMIT_IN_BYTES: u64 = 256 * 1024 * 1024;
pub const ENTRY_LIMIT: usize = 200_000;
const TEMPORARY_SUFFIX: &str = ".tmp";
const LOCK_ATTEMPTS: usize = 20;
const LOCK_RETRY_DELAY: Duration = Duration::from_millis(5);
static TEMPORARY_ID: AtomicU64 = AtomicU64::new(0);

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

    pub(super) fn is_valid(&self) -> bool {
        let mut previous = 0usize;
        for &end in &self.ends {
            let end = end as usize;
            if end < previous || end > self.bytes.len() || !self.bytes.is_char_boundary(end) {
                return false;
            }
            previous = end;
        }
        true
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
    let file = fs::File::open(path).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > STORE_LIMIT_IN_BYTES {
        return None;
    }
    let mut payload = Vec::with_capacity(metadata.len() as usize);
    file.take(STORE_LIMIT_IN_BYTES + 1).read_to_end(&mut payload).ok()?;
    if payload.len() as u64 > STORE_LIMIT_IN_BYTES {
        return None;
    }
    codec().deserialize(&payload).ok()
}

pub(super) fn write_store(path: &Path, store: &impl Serialize) -> std::io::Result<()> {
    let payload = codec()
        .serialize(store)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    atomic_write(path, &payload)
}

pub(super) fn ensure_gitignore(cache_directory: &Path) -> std::io::Result<()> {
    let path = cache_directory.join(".gitignore");
    if fs::read(&path).map(|payload| payload == b"*\n").unwrap_or(false) {
        return Ok(());
    }
    atomic_write(&path, b"*\n")
}

pub(super) struct StoreLock {
    _file: fs::File,
}

pub(super) fn acquire_store_lock(store_path: &Path) -> Option<StoreLock> {
    let name = format!(".{}.lock", store_path.file_name()?.to_string_lossy());
    let lock_path = store_path.with_file_name(name);
    let file = open_lock_file(&lock_path).ok()?;
    for attempt in 0..LOCK_ATTEMPTS {
        match file.try_lock() {
            Ok(()) => return Some(StoreLock { _file: file }),
            Err(fs::TryLockError::WouldBlock) if attempt + 1 < LOCK_ATTEMPTS => {
                std::thread::sleep(LOCK_RETRY_DELAY);
            }
            Err(_) => return None,
        }
    }
    None
}

#[cfg(unix)]
fn open_lock_file(path: &Path) -> std::io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)
}

#[cfg(not(unix))]
fn open_lock_file(path: &Path) -> std::io::Result<fs::File> {
    OpenOptions::new().write(true).create(true).truncate(false).open(path)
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
