use std::fs;
use std::io::Read;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use bincode::Options;
use serde::{Deserialize, Serialize};

use crate::reports::findings::Finding;
use crate::services::cache_files::{atomic_write, ensure_gitignore};

pub(super) const CACHE_VERSION: u32 = 1;
pub(super) const CACHE_LIMIT_IN_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct StoredPathChecks {
    pub(super) version: u32,
    pub(super) fingerprint: [u8; 32],
    pub(super) saved_at_ns: i64,
    pub(super) findings: Vec<Finding>,
}

pub(super) fn current_time_ns() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| i64::try_from(elapsed.as_nanos()).ok())
        .unwrap_or(0)
}

pub(super) fn partitioned_store_name(canonical_cwd: &Path, canonical_root: &Path) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"pristine-path-cache-partition-v1\0");
    hasher.update(canonical_cwd.to_string_lossy().as_bytes());
    hasher.update(b"\0");
    hasher.update(canonical_root.to_string_lossy().as_bytes());
    let hex = hasher.finalize().to_hex();
    format!("path-checks-{}.bin", &hex[..16])
}

fn codec() -> impl Options {
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .reject_trailing_bytes()
        .with_limit(CACHE_LIMIT_IN_BYTES)
}

pub(super) fn read_record(path: &Path) -> Option<StoredPathChecks> {
    let file = fs::File::open(path).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > CACHE_LIMIT_IN_BYTES {
        return None;
    }
    let mut payload = Vec::with_capacity(metadata.len() as usize);
    file.take(CACHE_LIMIT_IN_BYTES + 1).read_to_end(&mut payload).ok()?;
    if payload.len() as u64 > CACHE_LIMIT_IN_BYTES {
        return None;
    }
    let record: StoredPathChecks = codec().deserialize(&payload).ok()?;
    (record.version == CACHE_VERSION).then_some(record)
}

pub(super) fn write_record(cache_dir: &Path, store_path: &Path, record: &StoredPathChecks) -> std::io::Result<()> {
    fs::create_dir_all(cache_dir)?;
    ensure_gitignore(cache_dir)?;
    let mut payload = Vec::new();
    codec()
        .serialize_into(&mut payload, record)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    atomic_write(store_path, &payload)
}
