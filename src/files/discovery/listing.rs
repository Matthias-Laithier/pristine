use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::files::classification::roles::{CACHE_DIRECTORIES, VENDORED_DIRECTORIES};
use crate::files::git;
use crate::files::paths::{FileStat, PathResolver, has_fresh_stats, is_file, realpath, record_discovered_file_stats};

use super::git_fast::{
    FastEntry, cached_ls_files_resolved, fast_git_files_resolved, filter_entries, store_ls_files_cache_resolved,
};

const PARALLEL_STAT_THRESHOLD: usize = 256;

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
        let trimmed = root.trim_end_matches('/');
        if trimmed.is_empty() { "/" } else { trimmed }.to_string()
    } else {
        concat_two(root, parent)
    };
    let base = resolver.map_or(base.clone(), |resolver| resolver.resolve_dir(&base));
    concat_two(base.trim_end_matches('/'), "/")
}

fn listed_prefixes<'a>(root: &str, names: &[&'a str], resolver: Option<&PathResolver>) -> FxHashMap<&'a str, String> {
    let mut prefixes: FxHashMap<&'a str, String> = FxHashMap::default();
    for &name in names {
        let parent = name.rfind('/').map_or("", |index| &name[..index]);
        prefixes
            .entry(parent)
            .or_insert_with(|| listed_prefix(root, parent, resolver));
    }
    prefixes
}

fn concat_two(first: &str, second: &str) -> String {
    let mut joined = String::with_capacity(first.len() + second.len());
    joined.push_str(first);
    joined.push_str(second);
    joined
}

fn shown_path(name: &str, prefixes: &FxHashMap<&str, String>, root: &str, resolve: bool) -> Option<String> {
    let (parent, basename) = name.rfind('/').map_or(("", name), |i| (&name[..i], &name[i + 1..]));
    let prefix = prefixes.get(parent).filter(|prefix| !prefix.is_empty())?;
    Some(if resolve {
        concat_two(prefix, basename)
    } else {
        concat_two(root, name)
    })
}

fn listed_stat(
    name: &str,
    prefixes: &FxHashMap<&str, String>,
    root: &str,
    relative_probe: bool,
    resolve: bool,
) -> Option<(String, Option<FileStat>)> {
    let shown = shown_path(name, prefixes, root, resolve)?;
    let probe = relative_probe.then_some(name);
    let stat = FileStat::from_metadata(&fs::symlink_metadata(probe.unwrap_or(&shown)).ok()?);
    if stat.is_file() {
        return Some((shown, Some(stat)));
    }
    (stat.is_symlink() && is_file(probe.unwrap_or(&shown)))
        .then(|| (if resolve { realpath(&shown) } else { shown }, None))
}

fn collect_listed(entries: Vec<Option<(String, Option<FileStat>)>>) -> Vec<String> {
    if !has_fresh_stats() {
        return entries.into_iter().flatten().map(|(shown, _)| shown).collect();
    }
    let mut files = Vec::with_capacity(entries.len());
    let mut recorded = Vec::with_capacity(entries.len());
    for (shown, stat) in entries.into_iter().flatten() {
        if let Some(stat) = stat {
            recorded.push((shown.clone(), stat));
        }
        files.push(shown);
    }
    record_discovered_file_stats(recorded);
    files
}

fn matches_target(name: &str, target: &str) -> bool {
    let target = target.trim_end_matches('/');
    name == target || (name.starts_with(target) && name.as_bytes().get(target.len()) == Some(&b'/'))
}

fn filter_names<'a>(names: &'a [String], targets: &[String]) -> Vec<&'a str> {
    if targets.is_empty() {
        return names.iter().map(String::as_str).collect();
    }
    names
        .iter()
        .map(String::as_str)
        .filter(|name| targets.iter().any(|target| matches_target(name, target)))
        .collect()
}

fn format_fast_entry(
    entry: &FastEntry,
    prefixes: &FxHashMap<&str, String>,
    root: &str,
    resolve: bool,
) -> Option<(String, Option<FileStat>)> {
    let shown = shown_path(&entry.name, prefixes, root, resolve)?;
    if entry.is_symlink {
        return Some((if resolve { realpath(&shown) } else { shown }, None));
    }
    Some((shown, entry.stat))
}

fn listed_from_fast(
    directory: &Path,
    entries: &[FastEntry],
    targets: &[String],
    resolver: Option<&PathResolver>,
) -> Vec<String> {
    let filtered = filter_entries(entries, targets);
    let root = format!("{}/", directory.to_string_lossy().trim_end_matches('/'));
    let names: Vec<&str> = filtered.iter().map(|entry| entry.name.as_str()).collect();
    let prefixes = listed_prefixes(&root, &names, resolver);
    let resolve = resolver.is_some();
    let mapped = filtered
        .iter()
        .map(|entry| format_fast_entry(entry, &prefixes, &root, resolve))
        .collect();
    collect_listed(mapped)
}

fn listed_from_names(
    directory: &Path,
    names: &[String],
    targets: &[String],
    resolver: Option<&PathResolver>,
    current: &str,
) -> Vec<String> {
    let filtered = filter_names(names, targets);
    let directory_string = directory.to_string_lossy().into_owned();
    let root = format!("{}/", directory_string.trim_end_matches('/'));
    let relative_probe = directory_string == current;
    let prefixes = listed_prefixes(&root, &filtered, resolver);
    let resolve = resolver.is_some();
    let stat = |name: &&str| listed_stat(name, &prefixes, &root, relative_probe, resolve);
    let entries = if filtered.len() >= PARALLEL_STAT_THRESHOLD {
        filtered.par_iter().map(stat).collect()
    } else {
        filtered.iter().map(stat).collect()
    };
    collect_listed(entries)
}

pub(crate) fn listed_file_strings_resolved(
    directory: &Path,
    dir_real: &Path,
    targets: &[String],
    resolver: Option<&PathResolver>,
    current: &str,
) -> Option<Vec<String>> {
    if let Some(cached) = cached_ls_files_resolved(dir_real) {
        return cached.map(|names| listed_from_names(directory, &names, targets, resolver, current));
    }
    if let Some(fast_entries) = fast_git_files_resolved(dir_real) {
        store_ls_files_cache_resolved(dir_real, &fast_entries);
        return Some(listed_from_fast(directory, &fast_entries, targets, resolver));
    }
    let names = git::ls_files_cached_arc(directory, &git::UNIGNORED_FILES, &[])?;
    Some(listed_from_names(directory, &names, targets, resolver, current))
}

pub(crate) fn listed_file_strings(directory: &Path, targets: &[String]) -> Option<Vec<String>> {
    let dir_real = PathBuf::from(realpath(&directory.to_string_lossy()));
    listed_file_strings_resolved(directory, &dir_real, targets, None, "")
}
