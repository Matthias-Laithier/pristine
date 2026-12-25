use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use bincode::Options;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};

use crate::files::paths::FileStat;
use crate::files::paths::markers::GIT_MARKER_BIT;
use crate::reports::findings::Finding;
use crate::services::cache_files::{atomic_write, compress_lz4, decompress_lz4, ensure_gitignore};

pub(super) const CACHE_VERSION: u32 = 2;
pub(super) const CACHE_LIMIT_IN_BYTES: u64 = 16 * 1024 * 1024;
const UNCOMPRESSED_CACHE_LIMIT_IN_BYTES: u64 = 128 * 1024 * 1024;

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
        .with_limit(UNCOMPRESSED_CACHE_LIMIT_IN_BYTES)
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
    let raw = decompress_lz4(&payload, UNCOMPRESSED_CACHE_LIMIT_IN_BYTES)?;
    let record: StoredPathChecks = codec().deserialize(&raw).ok()?;
    (record.version == CACHE_VERSION).then_some(record)
}

pub(super) fn write_record(cache_dir: &Path, store_path: &Path, record: &StoredPathChecks) -> std::io::Result<()> {
    fs::create_dir_all(cache_dir)?;
    ensure_gitignore(cache_dir)?;
    let raw = codec()
        .serialize(record)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    let payload = compress_lz4(&raw);
    if payload.len() as u64 > CACHE_LIMIT_IN_BYTES {
        return Err(std::io::Error::other("path cache write skipped"));
    }
    atomic_write(store_path, &payload)
}

pub(super) type StatMap = FxHashMap<String, FileStat>;

pub(super) fn lookup_stat(location: &Path, alt_key: Option<&str>, cached_stats: Option<&StatMap>) -> Option<FileStat> {
    if let Some(stats) = cached_stats {
        if let Some(key) = alt_key
            && let Some(stat) = stats.get(key)
        {
            return stat.is_file().then_some(*stat);
        }
        if let Some(stat) = stats.get(location.to_string_lossy().as_ref()) {
            return stat.is_file().then_some(*stat);
        }
    }
    let meta = fs::symlink_metadata(location).ok()?;
    if meta.is_file() {
        return Some(FileStat::from_metadata(&meta));
    }
    if meta.file_type().is_symlink() {
        let target = fs::metadata(location).ok()?;
        return target.is_file().then(|| FileStat::from_metadata(&target));
    }
    None
}

pub(super) fn hash_stat(hasher: &mut blake3::Hasher, stat: FileStat) {
    hasher.update(&stat.dev.to_le_bytes());
    hasher.update(&stat.ino.to_le_bytes());
    hasher.update(&stat.size.to_le_bytes());
    hasher.update(&stat.mtime_ns.to_le_bytes());
    hasher.update(&stat.ctime_ns.to_le_bytes());
}

pub(super) fn resolve_location_into(buf: &mut PathBuf, base_dir: &Path, path_str: &str) {
    buf.clear();
    let parsed = Path::new(path_str);
    if !parsed.is_absolute() {
        buf.push(base_dir);
    }
    buf.push(parsed);
}

fn pop_parent(normalized: &mut PathBuf) {
    match normalized.components().next_back() {
        Some(Component::Normal(_)) => {
            normalized.pop();
        }
        Some(Component::RootDir | Component::Prefix(_)) => {}
        _ => normalized.push(Component::ParentDir),
    }
}

pub(super) fn normalize_path(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => pop_parent(&mut normalized),
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

fn parent_dir_slice(path_str: &str) -> &str {
    match path_str.rsplit_once('/') {
        Some(("", _)) if path_str.starts_with('/') => "/",
        Some((parent, _)) => parent,
        None => "",
    }
}

fn has_git_marker(dir: &Path, markers: Option<&FxHashMap<PathBuf, u32>>) -> bool {
    if let Some(&mask) = markers.and_then(|map| map.get(dir)) {
        return mask & GIT_MARKER_BIT != 0;
    }
    fs::symlink_metadata(dir.join(".git")).is_ok()
}

pub(super) fn collect_ancestor_dirs(
    canonical_cwd: &Path,
    canonical_root: &Path,
    files: &[String],
    markers: Option<&FxHashMap<PathBuf, u32>>,
) -> Vec<PathBuf> {
    let raw_parents: FxHashSet<&str> = files.iter().map(|path| parent_dir_slice(path)).collect();
    let root_is_git = has_git_marker(canonical_root, markers);
    let mut visited: FxHashSet<PathBuf> = FxHashSet::default();
    let mut resolved = PathBuf::new();
    for parent in raw_parents {
        resolve_location_into(&mut resolved, canonical_cwd, parent);
        let normalized = normalize_path(&resolved);
        walk_to_root(&normalized, canonical_root, root_is_git, markers, &mut visited);
    }
    let mut dirs: Vec<PathBuf> = visited.into_iter().collect();
    dirs.sort();
    dirs
}

fn walk_to_root(
    start: &Path,
    root: &Path,
    root_is_git: bool,
    markers: Option<&FxHashMap<PathBuf, u32>>,
    visited: &mut FxHashSet<PathBuf>,
) {
    let mut cursor = Some(start);
    while let Some(dir) = cursor {
        if !visited.insert(dir.to_path_buf()) {
            break;
        }
        if root_is_git && dir == root {
            break;
        }
        let check_git = !root_is_git || !dir.starts_with(root);
        if check_git && has_git_marker(dir, markers) {
            break;
        }
        cursor = dir.parent();
    }
}
