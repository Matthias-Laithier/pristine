use std::borrow::Cow;
use std::fs;
use std::path::{Component, Path, PathBuf};

use rayon::prelude::*;
use rustc_hash::FxHashMap;

use crate::files::paths::{FileStat, realpath, with_discovered_file_stats};

use super::entries::StatSignature;
use super::store::PARALLEL_MINIMUM;

pub(super) enum StatLookup {
    Regular(StatSignature),
    Symlink(StatSignature),
}

impl StatLookup {
    pub(super) fn signature(&self) -> StatSignature {
        match *self {
            Self::Regular(signature) | Self::Symlink(signature) => signature,
        }
    }
}

pub(super) fn is_valid_key(path: &str) -> bool {
    if path.is_empty() || path.contains('\0') {
        return false;
    }
    #[cfg(unix)]
    if !path.contains("..") {
        return true;
    }
    let parsed = Path::new(path);
    if parsed.is_absolute() {
        !parsed.components().any(|component| component == Component::ParentDir)
    } else {
        !parsed.components().any(|component| {
            matches!(
                component,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    }
}

pub(super) fn resolve_path(base: &Path, path: &str) -> PathBuf {
    let candidate = Path::new(path);
    if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        base.join(candidate)
    }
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

pub(super) fn is_discovered_file(path: &str, base: &Path, cached_stats: Option<&FxHashMap<String, FileStat>>) -> bool {
    let parsed = Path::new(path);
    let location = stat_location(parsed, base);
    cached_stat(cached_stats, parsed, location.as_ref()).is_some_and(FileStat::is_file)
}

fn cached_stat_lookup(stats: &FxHashMap<String, FileStat>, path: &Path, location: &Path) -> Option<StatLookup> {
    if let Some(stat) = cached_stat(Some(stats), path, location) {
        return stat
            .is_file()
            .then(|| StatLookup::Regular(StatSignature::from_file_stat(stat)));
    }
    let resolved = realpath(location.to_string_lossy().as_ref());
    stats
        .get(&resolved)
        .filter(|stat| stat.is_file())
        .map(|stat| StatLookup::Symlink(StatSignature::from_file_stat(stat)))
}

pub(super) fn file_stat_lookup(
    path: &Path,
    location: &Path,
    cached_stats: Option<&FxHashMap<String, FileStat>>,
) -> Option<StatLookup> {
    if let Some(stats) = cached_stats.filter(|stats| !stats.is_empty())
        && let Some(lookup) = cached_stat_lookup(stats, path, location)
    {
        return Some(lookup);
    }
    let metadata = fs::symlink_metadata(location).ok()?;
    if metadata.is_file() {
        return Some(StatLookup::Regular(StatSignature::from_metadata(&metadata)));
    }
    if metadata.file_type().is_symlink() {
        let target = fs::metadata(location).ok()?;
        return target
            .is_file()
            .then(|| StatLookup::Symlink(StatSignature::from_metadata(&target)));
    }
    None
}

pub(super) fn find_deleted_paths<'a>(base: &Path, paths: impl Iterator<Item = &'a String>) -> Vec<String> {
    let to_check: Vec<String> = with_discovered_file_stats(|cached_stats| {
        paths
            .filter(|path| !is_discovered_file(path, base, cached_stats))
            .cloned()
            .collect()
    });
    if to_check.is_empty() {
        return Vec::new();
    }
    if to_check.len() >= PARALLEL_MINIMUM {
        to_check
            .into_par_iter()
            .filter(|path| !resolve_path(base, path).is_file())
            .collect()
    } else {
        to_check
            .into_iter()
            .filter(|path| !resolve_path(base, path).is_file())
            .collect()
    }
}

pub(super) fn file_stat_signature(
    path: &Path,
    base: &Path,
    cached_stats: Option<&FxHashMap<String, FileStat>>,
) -> Option<StatSignature> {
    let location = stat_location(path, base);
    file_stat_lookup(path, location.as_ref(), cached_stats).map(|lookup| lookup.signature())
}
