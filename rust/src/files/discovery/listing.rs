use std::borrow::Cow;
use std::collections::hash_map::Entry as MapEntry;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::files::classification::roles::{CACHE_DIRECTORIES, VENDORED_DIRECTORIES};
use crate::files::git;
use crate::files::paths::{FileStat, PathResolver, is_file, pure_path_string, realpath, record_discovered_file_stat};

const PARALLEL_STAT_THRESHOLD: usize = 256;
const PARALLEL_WALK_THRESHOLD: usize = 2;

pub static IGNORED_DIRECTORY_NAMES: LazyLock<FxHashSet<&'static str>> = LazyLock::new(|| {
    VENDORED_DIRECTORIES
        .iter()
        .copied()
        .chain(CACHE_DIRECTORIES.iter().copied())
        .collect()
});

fn listed_prefix(root: &str, parent: &str, resolver: Option<&PathResolver>) -> String {
    if parent.split('/').any(|part| IGNORED_DIRECTORY_NAMES.contains(part)) {
        return String::new();
    }
    let base = if parent.is_empty() {
        match root.trim_end_matches('/') {
            "" => "/".to_string(),
            trimmed => trimmed.to_string(),
        }
    } else {
        format!("{root}{parent}")
    };
    let base = match resolver {
        Some(resolver) => resolver.resolve_dir(&base),
        None => base,
    };
    format!("{}/", base.trim_end_matches('/'))
}

fn listed_prefixes<'a>(root: &str, names: &'a [String], resolver: Option<&PathResolver>) -> FxHashMap<&'a str, String> {
    let mut prefixes: FxHashMap<&'a str, String> = FxHashMap::default();
    for name in names {
        let parent = name.rfind('/').map_or("", |index| &name[..index]);
        if let MapEntry::Vacant(entry) = prefixes.entry(parent) {
            entry.insert(listed_prefix(root, parent, resolver));
        }
    }
    prefixes
}

fn listed_entry(shown: String, stat: FileStat, probe: &str, resolve: bool) -> Option<(String, Option<FileStat>)> {
    if stat.is_file() {
        return Some((shown, Some(stat)));
    }
    if stat.is_symlink() && is_file(probe) {
        return Some((if resolve { realpath(&shown) } else { shown }, None));
    }
    None
}

fn listed_stat(
    name: &str,
    prefixes: &FxHashMap<&str, String>,
    root: &str,
    relative_probe: bool,
    resolve: bool,
) -> Option<(String, Option<FileStat>)> {
    let (parent, basename) = name
        .rfind('/')
        .map_or(("", name), |index| (&name[..index], &name[index + 1..]));
    let prefix = prefixes.get(parent)?;
    if prefix.is_empty() {
        return None;
    }
    let shown = if resolve {
        format!("{prefix}{basename}")
    } else {
        format!("{root}{name}")
    };
    let probe = match relative_probe {
        true => Cow::Borrowed(name),
        false => Cow::Owned(format!("{root}{name}")),
    };
    let stat = FileStat::from_metadata(&fs::symlink_metadata(&*probe).ok()?);
    listed_entry(shown, stat, probe.as_ref(), resolve)
}

pub(crate) fn listed_file_strings(
    directory: &Path,
    targets: &[String],
    resolver: Option<&PathResolver>,
    current: &str,
) -> Option<Vec<String>> {
    let names = git::ls_files_with_paths(directory, &git::UNIGNORED_FILES, targets)?;
    let directory_string = directory.to_string_lossy().into_owned();
    let root = format!("{}/", directory_string.trim_end_matches('/'));
    let relative_probe = directory_string == current;
    let prefixes = listed_prefixes(&root, &names, resolver);
    let resolve = resolver.is_some();
    let stat = |name: &String| listed_stat(name, &prefixes, &root, relative_probe, resolve);
    let entries: Vec<Option<(String, Option<FileStat>)>> = if names.len() >= PARALLEL_STAT_THRESHOLD {
        names.par_iter().map(stat).collect()
    } else {
        names.iter().map(stat).collect()
    };
    let mut files: Vec<String> = Vec::with_capacity(entries.len());
    for (shown, stat) in entries.into_iter().flatten() {
        if let Some(stat) = stat {
            record_discovered_file_stat(&shown, stat);
        }
        files.push(shown);
    }
    Some(files)
}

enum Scanned {
    Directory(String),
    File(String),
    Skip,
}

fn classify_entry(entry: &fs::DirEntry) -> Scanned {
    let name = entry.file_name();
    let name = name.to_string_lossy();
    if name.starts_with('.') {
        return Scanned::Skip;
    }
    let Ok(file_type) = entry.file_type() else {
        return Scanned::Skip;
    };
    let path = || entry.path().to_string_lossy().into_owned();
    if file_type.is_dir() {
        return match IGNORED_DIRECTORY_NAMES.contains(name.as_ref()) {
            true => Scanned::Skip,
            false => Scanned::Directory(path()),
        };
    }
    match fs::metadata(entry.path()).is_ok_and(|metadata| metadata.is_file()) {
        true => Scanned::File(path()),
        false => Scanned::Skip,
    }
}

fn descend_directories(pending: Vec<String>) -> Vec<String> {
    let descendants: Vec<Vec<String>> = if pending.len() >= PARALLEL_WALK_THRESHOLD {
        pending
            .into_par_iter()
            .rev()
            .map(|base| scan_directory(&base))
            .collect()
    } else {
        pending.iter().rev().map(|base| scan_directory(base)).collect()
    };
    descendants.into_iter().flatten().collect()
}

fn scan_directory(base: &str) -> Vec<String> {
    let Ok(entries) = fs::read_dir(base) else {
        return Vec::new();
    };
    let mut files: Vec<String> = Vec::new();
    let mut pending: Vec<String> = Vec::new();
    for entry in entries.flatten() {
        match classify_entry(&entry) {
            Scanned::Directory(path) => pending.push(path),
            Scanned::File(path) => files.push(path),
            Scanned::Skip => {}
        }
    }
    files.extend(descend_directories(pending));
    files
}

pub(crate) fn walked_file_strings(directory: &Path) -> Vec<String> {
    scan_directory(&directory.to_string_lossy())
}

pub fn walked_files(directory: &Path) -> Vec<PathBuf> {
    walked_file_strings(directory)
        .into_iter()
        .map(|file| PathBuf::from(pure_path_string(&file)))
        .collect()
}
