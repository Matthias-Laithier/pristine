use std::path::{Path, PathBuf};

use rayon::prelude::*;
use rustc_hash::FxHashSet;

use crate::files::git;
use crate::files::paths::{
    PathResolver, current_dir, discovery_resolver, is_dir, is_file, join_path, pure_path_string, realpath,
};

use super::glob::exclude_matcher;
use super::listing::{listed_file_strings, listed_file_strings_resolved};
use super::walk::{walked_file_strings, walked_files};

const PARALLEL_FILTER_THRESHOLD: usize = 2048;
const PARALLEL_SORT_THRESHOLD: usize = 4096;

fn path_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

pub fn relative_to(resolved: &str, current: &str) -> String {
    if resolved == current {
        return ".".to_string();
    }
    let prefix = format!("{}/", current.trim_end_matches('/'));
    resolved.strip_prefix(&prefix).unwrap_or(resolved).to_string()
}

pub fn display_path(path: &Path) -> String {
    relative_to(&realpath(&path_string(path)), &current_dir())
}

pub(crate) fn resolve_paths<S: AsRef<Path>>(files: &[S], current: &str, resolver: &PathResolver) -> Vec<String> {
    let candidates: Vec<String> = files
        .iter()
        .map(|file| resolver.candidate(&join_path(current, &file.as_ref().to_string_lossy())))
        .collect();
    resolver.resolve_recorded_batch(candidates)
}

pub fn display_paths<S: AsRef<Path>>(files: &[S]) -> Vec<String> {
    let current = current_dir();
    resolve_paths(files, &current, &PathResolver::new())
        .into_iter()
        .map(|path| relative_to(&path, &current))
        .collect()
}

pub fn missing_paths(paths: &[PathBuf]) -> Vec<String> {
    paths
        .iter()
        .filter(|path| !is_file(path) && !is_dir(path))
        .map(|path| display_path(path))
        .collect()
}

struct Partitioned {
    files: Vec<String>,
    groups: Vec<(PathBuf, Vec<(PathBuf, String)>)>,
    ungrouped: Vec<PathBuf>,
}

fn relative_name(resolved: &Path, root: &Path) -> String {
    if resolved == root {
        return ".".to_string();
    }
    resolved.strip_prefix(root).map_or_else(
        |_| path_string(resolved),
        |relative| relative.to_string_lossy().into_owned(),
    )
}

fn partition_paths(paths: &[PathBuf]) -> Partitioned {
    let mut partitioned = Partitioned {
        files: Vec::new(),
        groups: Vec::new(),
        ungrouped: Vec::new(),
    };
    for path in paths {
        add_path(&mut partitioned, path);
    }
    partitioned
}

fn add_path(partitioned: &mut Partitioned, path: &Path) {
    if is_file(path) {
        partitioned.files.push(path_string(path));
    } else if is_dir(path) {
        add_directory(partitioned, path);
    }
}

fn add_directory(partitioned: &mut Partitioned, path: &Path) {
    let resolved = PathBuf::from(realpath(&path_string(path)));
    match git::repository_root(&resolved) {
        Some(root) => {
            let entry = (path.to_path_buf(), relative_name(&resolved, &root));
            push_group(&mut partitioned.groups, root, entry);
        }
        None => partitioned.ungrouped.push(path.to_path_buf()),
    }
}

fn push_group(groups: &mut Vec<(PathBuf, Vec<(PathBuf, String)>)>, root: PathBuf, entry: (PathBuf, String)) {
    match groups.iter_mut().find(|(group_root, _)| *group_root == root) {
        Some((_, entries)) => entries.push(entry),
        None => groups.push((root, vec![entry])),
    }
}

fn group_targets(entries: &[(PathBuf, String)]) -> Vec<String> {
    if entries.iter().any(|(_, relative)| relative == ".") {
        return Vec::new();
    }
    let mut seen: FxHashSet<&str> = FxHashSet::default();
    entries
        .iter()
        .filter(|(_, relative)| seen.insert(relative.as_str()))
        .map(|(_, relative)| relative.clone())
        .collect()
}

fn expand_all(paths: &[PathBuf], current: &str) -> Vec<String> {
    let Partitioned {
        files,
        groups,
        mut ungrouped,
    } = partition_paths(paths);
    let resolver = discovery_resolver(current);
    let mut resolved: Vec<String> = Vec::new();
    for (root, entries) in groups {
        match listed_file_strings_resolved(&root, &root, &group_targets(&entries), Some(&resolver), current) {
            Some(listed) => resolved.extend(listed),
            None => extend_ungrouped(&mut ungrouped, entries),
        }
    }
    let mut files = files;
    for directory in &ungrouped {
        files.extend(walked_file_strings(directory));
    }
    resolved.extend(resolve_paths(&files, current, &resolver));
    resolved
}

fn extend_ungrouped(ungrouped: &mut Vec<PathBuf>, entries: Vec<(PathBuf, String)>) {
    ungrouped.extend(entries.into_iter().map(|(path, _)| path));
}

pub fn expand(path: &Path) -> Vec<PathBuf> {
    if is_file(path) {
        return vec![PathBuf::from(pure_path_string(&path_string(path)))];
    }
    let listed = if is_dir(path) {
        listed_file_strings(path, &[])
    } else {
        Some(Vec::new())
    };
    match listed {
        Some(listed) => listed
            .into_iter()
            .map(|file| PathBuf::from(pure_path_string(&file)))
            .collect(),
        None => walked_files(path),
    }
}

fn shown_name(mut file: String, current: &str, prefix: &str) -> String {
    if file == current {
        return ".".to_string();
    }
    if file.starts_with(prefix) {
        file.drain(..prefix.len());
    }
    file
}

pub fn discover_files(paths: &[PathBuf], excludes: &[String]) -> Vec<String> {
    let current = current_dir();
    let prefix = format!("{}/", current.trim_end_matches('/'));
    let matcher = exclude_matcher(excludes);
    let files = expand_all(paths, &current);
    let filter = |file: String| {
        let shown_path = shown_name(file, &current, &prefix);
        (!matcher.is_match(&shown_path)).then_some(shown_path)
    };
    let mut shown: Vec<String> = if files.len() >= PARALLEL_FILTER_THRESHOLD {
        files.into_par_iter().filter_map(filter).collect()
    } else {
        files.into_iter().filter_map(filter).collect()
    };
    if shown.len() >= PARALLEL_SORT_THRESHOLD {
        shown.par_sort_unstable();
    } else {
        shown.sort_unstable();
    }
    shown.dedup();
    shown
}
