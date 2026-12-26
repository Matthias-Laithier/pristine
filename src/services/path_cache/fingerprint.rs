use std::path::{Path, PathBuf};
use std::sync::PoisonError;

use rayon::prelude::*;
use rustc_hash::FxHashMap;

use crate::files::paths::markers::MANIFEST_FILES;
use crate::files::paths::{FileStat, fresh_dir_markers_snapshot, with_discovered_file_stats};

use super::store::{StatMap, collect_ancestor_dirs, hash_stat, lookup_stat, resolve_location_into};

type MarkerMap = FxHashMap<PathBuf, u32>;

const FINGERPRINT_MAGIC: &[u8] = b"PRIPATH01\0";
const PARALLEL_MANIFEST_THRESHOLD: usize = 64;
pub(super) const RACY_WINDOW_NS: i64 = 2_000_000_000;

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
    canonical_root: &Path,
    files: &[String],
    check_ids: &[&str],
) -> Option<FingerprintResult> {
    let markers = fresh_dir_markers_snapshot();
    let guard = markers
        .as_ref()
        .map(|s| s.lock().unwrap_or_else(PoisonError::into_inner));
    let ctx = (toolchain, canonical_cwd, canonical_root, files, check_ids);
    with_discovered_file_stats(|stats| compute_fingerprint_inner(ctx, stats, guard.as_deref()))
}

fn compute_fingerprint_inner(
    (toolchain, cwd, root, files, check_ids): (&str, &Path, &Path, &[String], &[&str]),
    stats: Option<&StatMap>,
    markers: Option<&MarkerMap>,
) -> Option<FingerprintResult> {
    let mut hasher = blake3::Hasher::new();
    hasher.update(FINGERPRINT_MAGIC);
    hasher.update(toolchain.as_bytes());
    hasher.update(b"\0");
    hasher.update(cwd.to_string_lossy().as_bytes());
    hasher.update(b"\0");
    hash_sorted_check_ids(&mut hasher, check_ids);
    let max_file_ts = hash_sorted_files(&mut hasher, cwd, files, stats)?;
    let max_manifest_ts = hash_ancestor_manifests(&mut hasher, cwd, root, files, stats, markers);
    Some(FingerprintResult {
        digest: hasher.finalize().into(),
        max_timestamp_ns: max_file_ts.max(max_manifest_ts),
    })
}

fn hash_sorted_check_ids(hasher: &mut blake3::Hasher, check_ids: &[&str]) {
    let mut sorted = check_ids.to_vec();
    sorted.sort_unstable();
    hasher.update(&(sorted.len() as u64).to_le_bytes());
    for id in sorted {
        hasher.update(b"C");
        hasher.update(id.as_bytes());
        hasher.update(b"\0");
    }
}

fn hash_one_file(
    h: &mut blake3::Hasher,
    cwd: &Path,
    path_str: &str,
    stats: Option<&StatMap>,
    buf: &mut PathBuf,
) -> Option<i128> {
    resolve_location_into(buf, cwd, path_str);
    let stat = lookup_stat(buf, Some(path_str), stats)?;
    if !stat.is_file() {
        return None;
    }
    h.update(b"F");
    h.update(path_str.as_bytes());
    h.update(b"\0");
    hash_stat(h, stat);
    Some(stat.mtime_ns.max(stat.ctime_ns))
}

fn hash_sorted_files(
    hasher: &mut blake3::Hasher,
    canonical_cwd: &Path,
    files: &[String],
    stats: Option<&StatMap>,
) -> Option<i128> {
    hasher.update(&(files.len() as u64).to_le_bytes());
    let mut buf = PathBuf::new();
    let mut max_ts = i128::MIN;
    if files.windows(2).all(|w| w[0] <= w[1]) {
        for p in files {
            max_ts = max_ts.max(hash_one_file(hasher, canonical_cwd, p, stats, &mut buf)?);
        }
        return Some(max_ts);
    }
    let mut sorted: Vec<&str> = files.iter().map(String::as_str).collect();
    sorted.sort_unstable();
    for p in sorted {
        max_ts = max_ts.max(hash_one_file(hasher, canonical_cwd, p, stats, &mut buf)?);
    }
    Some(max_ts)
}

fn probe_dir_manifests(
    cwd: &Path,
    dir: &Path,
    stats: Option<&StatMap>,
    markers: Option<&MarkerMap>,
) -> Vec<(usize, FileStat)> {
    let dir_mask = markers.and_then(|map| map.get(dir).copied());
    if dir_mask == Some(0) {
        return Vec::new();
    }
    let mut buf = PathBuf::new();
    MANIFEST_FILES
        .iter()
        .enumerate()
        .filter(|(idx, _)| !dir_mask.is_some_and(|mask| mask & (1u32 << idx) == 0))
        .filter_map(|(idx, name)| {
            buf.clear();
            buf.push(dir);
            buf.push(name);
            let rel = buf.strip_prefix(cwd).ok().map(|p| p.to_string_lossy());
            lookup_stat(&buf, rel.as_deref(), stats).map(|stat| (idx, stat))
        })
        .collect()
}

fn feed_dir_manifests(hasher: &mut blake3::Hasher, dir: &Path, hits: &[(usize, FileStat)], buf: &mut PathBuf) -> i128 {
    let (mut max_ts, mut pos) = (i128::MIN, 0);
    for (idx, name) in MANIFEST_FILES.iter().enumerate() {
        buf.clear();
        buf.push(dir);
        buf.push(name);
        let marker = hits.get(pos).filter(|(i, _)| *i == idx).map(|(_, s)| *s);
        pos += usize::from(marker.is_some());
        hasher.update(if marker.is_some() { b"P" } else { b"A" });
        hasher.update(buf.to_string_lossy().as_bytes());
        hasher.update(b"\0");
        if let Some(stat) = marker {
            max_ts = max_ts.max(stat.mtime_ns).max(stat.ctime_ns);
            hash_stat(hasher, stat);
        }
    }
    max_ts
}

fn hash_ancestor_manifests(
    hasher: &mut blake3::Hasher,
    cwd: &Path,
    root: &Path,
    files: &[String],
    stats: Option<&StatMap>,
    markers: Option<&MarkerMap>,
) -> i128 {
    let dirs = collect_ancestor_dirs(cwd, root, files, markers);
    hasher.update(&(dirs.len() as u64).to_le_bytes());
    let parallel =
        dirs.len() >= PARALLEL_MANIFEST_THRESHOLD && markers.is_none_or(|m| dirs.iter().any(|d| !m.contains_key(d)));
    let probed: Vec<_> = if parallel {
        dirs.par_iter()
            .map(|d| probe_dir_manifests(cwd, d, stats, markers))
            .collect()
    } else {
        dirs.iter()
            .map(|d| probe_dir_manifests(cwd, d, stats, markers))
            .collect()
    };
    let mut buf = PathBuf::new();
    dirs.iter()
        .zip(&probed)
        .map(|(d, hits)| feed_dir_manifests(hasher, d, hits, &mut buf))
        .max()
        .unwrap_or(i128::MIN)
}
