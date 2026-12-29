use std::fs;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::services::cache_files::{atomic_write, compress_lz4, decompress_lz4};

use bincode::Options;
use rustc_hash::FxHashSet;
use serde::Serialize;
use serde::de::DeserializeOwned;

use super::entries::StatSignature;

pub const STORE_VERSION: u32 = 14;
pub const STORE_LIMIT_IN_BYTES: u64 = 256 * 1024 * 1024;
const UNCOMPRESSED_STORE_LIMIT_IN_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_COMPRESSION_FACTOR: u64 = 16;
pub const ENTRY_LIMIT: usize = 200_000;
pub(super) const DELTA_ENTRY_LIMIT: usize = 256;
pub(super) const DELTA_BYTE_LIMIT: u64 = 4 * 1024 * 1024;
pub(super) const PARALLEL_MINIMUM: usize = 128;
pub(super) const RACY_WINDOW_NS: i64 = 2_000_000_000;

pub(super) fn current_time_ns() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| i64::try_from(elapsed.as_nanos()).ok())
        .unwrap_or(0)
}
#[derive(Debug, Default)]
pub(super) struct StoreState {
    pub(super) base_signature: Option<StatSignature>,
    pub(super) delta_signature: Option<StatSignature>,
    pub(super) base_generation: Option<[u8; 16]>,
    pub(super) base_entry_count: usize,
    pub(super) delta_upserts: FxHashSet<String>,
    pub(super) delta_deletes: FxHashSet<String>,
}

impl StoreState {
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }
}

pub(super) fn codec_with_limit(limit: u64) -> impl Options {
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .reject_trailing_bytes()
        .with_limit(limit)
}

pub(super) fn delta_store_path(store_path: &Path) -> PathBuf {
    let stem = store_path.file_stem().unwrap_or_default().to_string_lossy();
    store_path.with_file_name(format!("{stem}.delta.bin"))
}

pub(super) fn facts_store_path(store_path: &Path) -> PathBuf {
    let stem = store_path.file_stem().unwrap_or_default().to_string_lossy();
    store_path.with_file_name(format!("{stem}.facts.bin"))
}

pub(super) fn store_signature(path: &Path) -> Option<StatSignature> {
    let metadata = fs::metadata(path).ok()?;
    metadata.is_file().then(|| StatSignature::from_metadata(&metadata))
}

pub(super) fn read_store<T: DeserializeOwned>(path: &Path) -> Option<(T, StatSignature)> {
    read_store_limited(path, STORE_LIMIT_IN_BYTES).ok().flatten()
}

fn uncompressed_limit(disk_limit: u64) -> u64 {
    disk_limit
        .saturating_mul(MAX_COMPRESSION_FACTOR)
        .min(UNCOMPRESSED_STORE_LIMIT_IN_BYTES)
}

pub(super) fn read_store_limited<T: DeserializeOwned>(
    path: &Path,
    limit: u64,
) -> Result<Option<(T, StatSignature)>, ()> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    let metadata = file.metadata().map_err(|_| ())?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err(());
    }
    let signature = StatSignature::from_metadata(&metadata);
    let mut payload = Vec::with_capacity(metadata.len() as usize);
    file.take(limit + 1).read_to_end(&mut payload).map_err(|_| ())?;
    if payload.len() as u64 > limit {
        return Err(());
    }
    let raw_limit = uncompressed_limit(limit);
    let raw = decompress_lz4(&payload, raw_limit).ok_or(())?;
    let decoded = codec_with_limit(raw_limit).deserialize(&raw).map_err(|_| ())?;
    Ok(Some((decoded, signature)))
}

pub(super) fn encode_store(store: &impl Serialize, capacity_hint: usize, limit: u64) -> std::io::Result<Vec<u8>> {
    let raw_limit = uncompressed_limit(limit);
    let mut raw = Vec::with_capacity(capacity_hint);
    codec_with_limit(raw_limit)
        .serialize_into(&mut raw, store)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    let compressed = compress_lz4(&raw);
    if compressed.len() as u64 > limit {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "compressed store exceeds limit",
        ));
    }
    Ok(compressed)
}

pub(super) fn write_store(path: &Path, store: &impl Serialize, capacity_hint: usize) -> std::io::Result<()> {
    let payload = encode_store(store, capacity_hint, STORE_LIMIT_IN_BYTES)?;
    atomic_write(path, &payload)
}

pub(super) fn remove_if_exists(path: &Path) -> std::io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}
