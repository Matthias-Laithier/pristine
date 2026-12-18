use std::borrow::Cow;
use std::fs;
use std::path::{Component, Path};

use rayon::prelude::*;
use rustc_hash::FxHashMap;

use crate::files::paths::{FileStat, realpath};

use super::entries::StatSignature;

pub(super) struct Located<'a> {
    pub(super) key: Cow<'a, str>,
    pub(super) source: &'a str,
    pub(super) base: &'a Path,
}

impl Located<'_> {
    pub(super) fn root<'a>(key: &'a str, source: &'a str, base: &'a Path) -> Located<'a> {
        Located {
            key: Cow::Borrowed(key),
            source,
            base,
        }
    }

    pub(super) fn signature(&self, cached: Option<&FxHashMap<String, FileStat>>) -> Option<StatSignature> {
        file_stat_signature(Path::new(self.source), self.base, cached)
    }
}

pub(super) fn relative_key(path: &str) -> Option<&str> {
    let relative = path.trim_start_matches("./");
    if relative.is_empty()
        || Path::new(relative).components().any(|component| {
            matches!(
                component,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return None;
    }
    Some(relative)
}

pub(super) fn stat_location<'a>(path: &'a Path, base: &Path) -> Cow<'a, Path> {
    if path.is_absolute() {
        Cow::Borrowed(path)
    } else {
        Cow::Owned(base.join(path))
    }
}

fn cached_stat<'a>(
    cached_stats: Option<&'a FxHashMap<String, FileStat>>,
    path: &Path,
    location: &Path,
) -> Option<&'a FileStat> {
    let stats = cached_stats?;
    let key = path.to_string_lossy();
    let stat = stats.get(key.as_ref());
    if stat.is_some() || path == location {
        return stat;
    }
    stats.get(location.to_string_lossy().as_ref())
}

fn existing_stat<'a>(
    cached_stats: Option<&'a FxHashMap<String, FileStat>>,
    path: &Path,
    location: &Path,
) -> Option<&'a FileStat> {
    let stats = cached_stats.filter(|stats| !stats.is_empty())?;
    cached_stat(Some(stats), path, location).or_else(|| {
        let resolved = realpath(location.to_string_lossy().as_ref());
        stats.get(&resolved)
    })
}

pub(super) fn stat_signature(
    path: &Path,
    base: &Path,
    cached_stats: Option<&FxHashMap<String, FileStat>>,
) -> Option<StatSignature> {
    let location = stat_location(path, base);
    cached_stat(cached_stats, path, location.as_ref())
        .map(StatSignature::from_file_stat)
        .or_else(|| {
            fs::metadata(location.as_ref())
                .ok()
                .map(|metadata| StatSignature::from_metadata(&metadata))
        })
}

pub(super) fn file_stat_signature(
    path: &Path,
    base: &Path,
    cached_stats: Option<&FxHashMap<String, FileStat>>,
) -> Option<StatSignature> {
    let location = stat_location(path, base);
    match existing_stat(cached_stats, path, location.as_ref()) {
        Some(stat) => stat.is_file().then(|| StatSignature::from_file_stat(stat)),
        None => fs::metadata(location.as_ref())
            .ok()
            .filter(|metadata| metadata.is_file())
            .map(|metadata| StatSignature::from_metadata(&metadata)),
    }
}

pub(super) fn stat_signatures<T: AsRef<Path> + Sync>(
    paths: &[T],
    parallel: bool,
    base: &Path,
    cached_stats: Option<&FxHashMap<String, FileStat>>,
) -> Vec<Option<StatSignature>> {
    if parallel {
        paths
            .par_iter()
            .map(|path| stat_signature(path.as_ref(), base, cached_stats))
            .collect()
    } else {
        paths
            .iter()
            .map(|path| stat_signature(path.as_ref(), base, cached_stats))
            .collect()
    }
}

pub(super) fn hash_stat(hasher: &mut blake3::Hasher, signature: StatSignature) {
    hasher.update(&signature.dev.to_le_bytes());
    hasher.update(&signature.ino.to_le_bytes());
    hasher.update(&signature.size.to_le_bytes());
    hasher.update(&signature.mtime_ns.to_le_bytes());
    hasher.update(&signature.ctime_ns.to_le_bytes());
}

pub(super) fn hash_timestamps(hasher: &mut blake3::Hasher, signature: StatSignature) {
    hasher.update(&signature.mtime_ns.to_le_bytes());
    hasher.update(&signature.ctime_ns.to_le_bytes());
}
