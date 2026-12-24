use std::fs;
use std::path::{Path, PathBuf};

use rustc_hash::{FxHashMap, FxHashSet};

use crate::files::paths::{FileStat, with_discovered_file_stats};

const FINGERPRINT_MAGIC: &[u8] = b"PRIPATH01\0";
pub(super) const RACY_WINDOW_NS: i64 = 2_000_000_000;
const MANIFEST_FILES: &[&str] = &[
    "pristine.toml",
    "pyproject.toml",
    "package.json",
    "Cargo.toml",
    "requirements.txt",
    "tsconfig.json",
    "tsconfig.app.json",
    "jsconfig.json",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct FingerprintResult {
    pub(super) digest: [u8; 32],
    pub(super) max_timestamp_ns: i128,
}

pub(super) fn is_racy(max_timestamp_ns: i128, saved_at_ns: i64, now_ns: i64) -> bool {
    if !cfg!(unix) || saved_at_ns <= RACY_WINDOW_NS || now_ns <= RACY_WINDOW_NS {
        return true;
    }
    let safe_before = i128::from(saved_at_ns.min(now_ns) - RACY_WINDOW_NS);
    max_timestamp_ns > safe_before
}

pub(super) fn compute_fingerprint(
    toolchain: &str,
    canonical_cwd: &Path,
    files: &[String],
    check_ids: &[&str],
) -> Option<FingerprintResult> {
    with_discovered_file_stats(|stats| compute_with_stats(toolchain, canonical_cwd, files, check_ids, stats))
}

type StatMap = FxHashMap<String, FileStat>;

fn compute_with_stats(
    toolchain: &str,
    canonical_cwd: &Path,
    files: &[String],
    check_ids: &[&str],
    stats: Option<&StatMap>,
) -> Option<FingerprintResult> {
    let mut hasher = blake3::Hasher::new();
    hasher.update(FINGERPRINT_MAGIC);
    hasher.update(toolchain.as_bytes());
    hasher.update(b"\0");
    hasher.update(canonical_cwd.to_string_lossy().as_bytes());
    hasher.update(b"\0");
    hash_sorted_check_ids(&mut hasher, check_ids);
    let max_file_ts = hash_sorted_files(&mut hasher, canonical_cwd, files, stats)?;
    let max_manifest_ts = hash_ancestor_manifests(&mut hasher, canonical_cwd, files, stats);
    Some(FingerprintResult {
        digest: hasher.finalize().into(),
        max_timestamp_ns: max_file_ts.max(max_manifest_ts),
    })
}

fn hash_sorted_check_ids(hasher: &mut blake3::Hasher, check_ids: &[&str]) {
    let mut sorted: Vec<&str> = check_ids.to_vec();
    sorted.sort_unstable();
    hasher.update(&(sorted.len() as u64).to_le_bytes());
    for id in sorted {
        hasher.update(b"C");
        hasher.update(id.as_bytes());
        hasher.update(b"\0");
    }
}

fn resolve_location(base_dir: &Path, path_str: &str) -> PathBuf {
    let parsed = Path::new(path_str);
    if parsed.is_absolute() {
        parsed.to_path_buf()
    } else {
        base_dir.join(parsed)
    }
}

fn hash_sorted_files(
    hasher: &mut blake3::Hasher,
    canonical_cwd: &Path,
    files: &[String],
    stats: Option<&StatMap>,
) -> Option<i128> {
    let mut sorted: Vec<&str> = files.iter().map(String::as_str).collect();
    sorted.sort_unstable();
    hasher.update(&(sorted.len() as u64).to_le_bytes());
    let mut max_ts = i128::MIN;
    for path_str in sorted {
        let location = resolve_location(canonical_cwd, path_str);
        let stat = lookup_stat(&location, Some(path_str), stats)?;
        if !stat.is_file() {
            return None;
        }
        hasher.update(b"F");
        hasher.update(path_str.as_bytes());
        hasher.update(b"\0");
        hash_stat(hasher, stat);
        max_ts = max_ts.max(stat.mtime_ns).max(stat.ctime_ns);
    }
    Some(max_ts)
}

fn hash_dir_manifests(hasher: &mut blake3::Hasher, cwd: &Path, dir: &Path, stats: Option<&StatMap>) -> i128 {
    let mut max_ts = i128::MIN;
    for name in MANIFEST_FILES {
        let candidate = dir.join(name);
        let rel = candidate.strip_prefix(cwd).ok().map(|p| p.to_string_lossy());
        let marker = lookup_stat(&candidate, rel.as_deref(), stats);
        hasher.update(if marker.is_some() { b"P" } else { b"A" });
        hasher.update(candidate.to_string_lossy().as_bytes());
        hasher.update(b"\0");
        if let Some(stat) = marker {
            max_ts = max_ts.max(stat.mtime_ns).max(stat.ctime_ns);
            hash_stat(hasher, stat);
        }
    }
    max_ts
}

fn hash_ancestor_manifests(hasher: &mut blake3::Hasher, cwd: &Path, files: &[String], stats: Option<&StatMap>) -> i128 {
    let dirs = collect_ancestor_dirs(cwd, files);
    hasher.update(&(dirs.len() as u64).to_le_bytes());
    dirs.iter()
        .map(|d| hash_dir_manifests(hasher, cwd, d, stats))
        .max()
        .unwrap_or(i128::MIN)
}

fn collect_ancestor_dirs(canonical_cwd: &Path, files: &[String]) -> Vec<PathBuf> {
    let mut visited: FxHashSet<PathBuf> = FxHashSet::default();
    for path_str in files {
        let full = resolve_location(canonical_cwd, path_str);
        if let Some(parent) = full.parent() {
            walk_to_git_root(parent, &mut visited);
        }
    }
    let mut dirs: Vec<PathBuf> = visited.into_iter().collect();
    dirs.sort();
    dirs
}

fn walk_to_git_root(start: &Path, visited: &mut FxHashSet<PathBuf>) {
    let mut cursor = Some(start);
    while let Some(dir) = cursor {
        if !visited.insert(dir.to_path_buf()) || fs::symlink_metadata(dir.join(".git")).is_ok() {
            break;
        }
        cursor = dir.parent();
    }
}

fn lookup_stat(location: &Path, alt_key: Option<&str>, cached_stats: Option<&StatMap>) -> Option<FileStat> {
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

fn hash_stat(hasher: &mut blake3::Hasher, stat: FileStat) {
    hasher.update(&stat.dev.to_le_bytes());
    hasher.update(&stat.ino.to_le_bytes());
    hasher.update(&stat.size.to_le_bytes());
    hasher.update(&stat.mtime_ns.to_le_bytes());
    hasher.update(&stat.ctime_ns.to_le_bytes());
}
