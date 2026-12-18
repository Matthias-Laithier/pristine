use std::borrow::Cow;
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use rustc_hash::FxHashMap;

use crate::files::classification::BINARY_SNIFF_BYTES;
use crate::files::paths::{FileStat, realpath};

use super::entries::StatSignature;

pub(super) fn is_valid_key(path: &str) -> bool {
    if path.is_empty() || path.contains('\0') {
        return false;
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

fn read_head(file: &mut fs::File, head: &mut [u8]) -> Option<usize> {
    let mut filled = 0;
    while filled < head.len() {
        match file.read(&mut head[filled..]) {
            Ok(0) => break,
            Ok(count) => filled += count,
            Err(_) => return None,
        }
    }
    Some(filled)
}

fn finish_hash(file: &mut fs::File, hasher: &mut blake3::Hasher) -> Option<[u8; 32]> {
    let mut buffer = [0u8; 65_536];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => return Some(hasher.finalize().into()),
            Ok(count) => {
                hasher.update(&buffer[..count]);
            }
            Err(_) => return None,
        }
    }
}

pub(super) fn hash_file(file: &mut fs::File) -> Option<[u8; 32]> {
    let mut hasher = blake3::Hasher::new();
    finish_hash(file, &mut hasher)
}

pub(super) fn matches_content_hash(location: &Path, expected: &[u8; 32], allow_head: bool) -> bool {
    let Ok(mut file) = fs::File::open(location) else {
        return false;
    };
    let mut head = [0u8; BINARY_SNIFF_BYTES];
    let Some(filled) = read_head(&mut file, &mut head) else {
        return false;
    };
    let mut hasher = blake3::Hasher::new();
    hasher.update(&head[..filled]);
    if (allow_head || filled < head.len()) && hasher.finalize().as_bytes() == expected {
        return true;
    }
    if filled < head.len() {
        return false;
    }
    finish_hash(&mut file, &mut hasher).is_some_and(|digest| &digest == expected)
}

pub(super) fn hash_stat(hasher: &mut blake3::Hasher, signature: StatSignature) {
    hasher.update(&signature.dev.to_le_bytes());
    hasher.update(&signature.ino.to_le_bytes());
    hasher.update(&signature.size.to_le_bytes());
    hasher.update(&signature.mtime_ns.to_le_bytes());
    hasher.update(&signature.ctime_ns.to_le_bytes());
}
