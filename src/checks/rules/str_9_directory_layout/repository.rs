use std::io::Read;
use std::path::Path;
use std::sync::LazyLock;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::checks::core::placement::common::{base_name, dir_of, disk_path};
use crate::files::classification::is_generated;
use crate::imports::paths::path_suffix;
use crate::imports::repository::files::{UNIGNORED_FILES, is_kept as repository_file_is_kept, ls_files};
use crate::imports::repository::graph::graph_suffixes;
use crate::imports::repository::roots::{GIT_ENTRY, PROJECT_MARKERS};
use crate::reports::outcomes::Outcome;

use super::cache::{DirectoryCache, is_file_at};
use super::status::CODE_SUFFIXES;

const HEADER_BYTES: u64 = 8192;

static LAYOUT_SUFFIXES: LazyLock<Vec<String>> = LazyLock::new(|| {
    let mut suffixes: Vec<String> = graph_suffixes().into_iter().map(str::to_string).collect();
    suffixes.extend(CODE_SUFFIXES.iter().map(|suffix| (*suffix).to_string()));
    suffixes.extend(CODE_SUFFIXES.iter().map(|suffix| suffix.to_uppercase()));
    suffixes.sort_unstable();
    suffixes.dedup();
    suffixes
});

static LAYOUT_SUFFIX_SET: LazyLock<FxHashSet<&'static str>> =
    LazyLock::new(|| LAYOUT_SUFFIXES.iter().map(String::as_str).collect());

fn is_generated_file(base: &str, path: &str) -> bool {
    let Ok(file) = std::fs::File::open(disk_path(base, path)) else {
        return false;
    };
    let mut bytes = Vec::new();
    if file.take(HEADER_BYTES).read_to_end(&mut bytes).is_err() {
        return false;
    }
    is_generated(&String::from_utf8_lossy(&bytes))
}

pub(super) fn layout_suffixes() -> &'static [String] {
    LAYOUT_SUFFIXES.as_slice()
}

pub(super) fn layout_suffix_set() -> &'static FxHashSet<&'static str> {
    &LAYOUT_SUFFIX_SET
}

fn unsafe_path(path: &str) -> bool {
    path.starts_with('/') || path.split('/').any(|part| part == "..")
}

fn fast_root<'a>(base: &'a str, paths: &[String]) -> Option<&'a Path> {
    if paths.iter().any(|path| unsafe_path(path)) {
        return None;
    }
    let root = Path::new(base);
    if std::fs::canonicalize(root).ok()?.as_path() != root
        || !root.join(GIT_ENTRY).exists()
        || !PROJECT_MARKERS.iter().any(|marker| root.join(marker).is_file())
    {
        return None;
    }
    Some(root)
}

fn listed_directories<'a>(
    listed_names: &'a [String],
    explicit: &FxHashSet<&str>,
    suffixes: &FxHashSet<&str>,
) -> FxHashMap<&'a str, Vec<&'a str>> {
    let mut kept_dirs: FxHashMap<&'a str, bool> = FxHashMap::default();
    let mut listed: FxHashMap<&'a str, Vec<&'a str>> = FxHashMap::default();
    for name in listed_names {
        let name = name.as_str();
        if explicit.contains(name) || !suffixes.contains(path_suffix(name)) {
            continue;
        }
        let directory = dir_of(name);
        let kept = *kept_dirs
            .entry(directory)
            .or_insert_with(|| repository_file_is_kept(name));
        if kept {
            listed.entry(directory).or_default().push(name);
        }
    }
    listed
}

fn extend_listed_directory(
    base: &str,
    directory: &str,
    names: &[&str],
    cache: &mut DirectoryCache,
    files: &mut Vec<String>,
) {
    match cache.read(base, directory) {
        Some(entries) => {
            let existing: FxHashSet<&str> = entries
                .iter()
                .filter(|entry| entry.is_file)
                .map(|entry| entry.name.as_str())
                .collect();
            files.extend(
                names
                    .iter()
                    .filter(|name| existing.contains(base_name(name)))
                    .map(|name| (*name).to_string()),
            );
        }
        None => files.extend(
            names
                .iter()
                .filter(|name| is_file_at(base, name))
                .map(|name| (*name).to_string()),
        ),
    }
}

pub(super) fn fast_repository_files(
    paths: &[String],
    base: &str,
    suffixes: &FxHashSet<&str>,
    cache: &mut DirectoryCache,
) -> Option<Vec<String>> {
    let root = fast_root(base, paths)?;
    let explicit: FxHashSet<&str> = paths.iter().map(String::as_str).collect();
    let listed_names = ls_files(root, UNIGNORED_FILES)?;
    let listed = listed_directories(&listed_names, &explicit, suffixes);
    cache.preload(base, listed.keys().copied());
    let mut files: Vec<String> = paths
        .iter()
        .filter(|path| suffixes.contains(path_suffix(path)))
        .cloned()
        .collect();
    for (directory, names) in &listed {
        extend_listed_directory(base, directory, names, cache, &mut files);
    }
    files.sort_unstable();
    files.dedup();
    Some(files)
}

pub(super) fn has_generated(base: &str, files: &[String], outcomes: Option<&FxHashMap<String, Outcome>>) -> bool {
    files
        .iter()
        .filter(|path| {
            outcomes.is_none_or(|outcomes| !matches!(outcomes.get(path.as_str()), Some(Outcome::Checked(_))))
        })
        .any(|path| is_generated_file(base, path))
}
