use std::fs;
use std::path::Path;

use rayon::prelude::*;
use rustc_hash::FxHashSet;

use crate::files::git::ignore::{IGNORE_FILE, Layer};
use crate::files::git::index::{Repository, is_nested_repository};

use super::consts::{DIRECTORY_SEPARATOR, GIT_ENTRY, MAX_ENTRY_NAME_BYTES, PARALLEL_DIRECTORY_THRESHOLD};

#[derive(Default)]
struct EntryScan {
    children: Vec<(String, bool)>,
    has_ignore: bool,
    nested: bool,
}

enum Scanned {
    Directory,
    File,
    Nested,
    Skip,
}

fn classify_child(
    kind: &fs::FileType,
    name: &str,
    indexed: &FxHashSet<&str>,
    relative: &str,
    child: &mut String,
) -> Scanned {
    if name == GIT_ENTRY {
        return Scanned::Nested;
    }
    if kind.is_dir() {
        return Scanned::Directory;
    }
    if !kind.is_file() && !kind.is_symlink() {
        return Scanned::Skip;
    }
    child_path(relative, name, child);
    match indexed.contains(child.as_str()) {
        true => Scanned::Skip,
        false => Scanned::File,
    }
}

pub(super) fn without_prefix<'a>(name: &'a str, prefix: &str) -> Option<&'a str> {
    if prefix.is_empty() {
        return Some(name);
    }
    name.strip_prefix(prefix)?.strip_prefix(DIRECTORY_SEPARATOR)
}

pub(super) fn native_selected(relative: &str, targets: &[String]) -> bool {
    targets.is_empty()
        || targets.iter().any(|target| {
            relative == target
                || relative
                    .strip_prefix(target.as_str())
                    .is_some_and(|rest| rest.starts_with(DIRECTORY_SEPARATOR))
        })
}

fn child_path(relative: &str, name: &str, child: &mut String) {
    child.clear();
    if !relative.is_empty() {
        child.push_str(relative);
        child.push(DIRECTORY_SEPARATOR);
    }
    child.push_str(name);
}

fn read_entries(directory: &Path, relative: &str, indexed: &FxHashSet<&str>) -> Option<EntryScan> {
    let entries = fs::read_dir(directory).ok()?;
    let mut scan = EntryScan::default();
    let mut child = String::with_capacity(relative.len() + MAX_ENTRY_NAME_BYTES);
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.as_ref() == IGNORE_FILE {
            scan.has_ignore = true;
        }
        match classify_child(&kind, &name, indexed, relative, &mut child) {
            Scanned::Directory => scan.children.push((name.into_owned(), true)),
            Scanned::File => scan.children.push((name.into_owned(), false)),
            Scanned::Nested => scan.nested = true,
            Scanned::Skip => {}
        }
    }
    Some(scan)
}

fn split_children(layers: &[&Layer], relative: &str, children: Vec<(String, bool)>) -> (Vec<String>, Vec<String>) {
    let mut files = Vec::new();
    let mut directories = Vec::new();
    let mut child = String::with_capacity(relative.len() + MAX_ENTRY_NAME_BYTES);
    for (name, is_directory) in children {
        child_path(relative, &name, &mut child);
        let ignored = layers
            .iter()
            .rev()
            .find_map(|layer| layer.decision(&child, is_directory))
            .unwrap_or(false);
        if ignored {
            continue;
        }
        if is_directory {
            directories.push(child.clone());
        } else {
            files.push(child.clone());
        }
    }
    (files, directories)
}

fn descend_all(
    root: &Path,
    indexed: &FxHashSet<&str>,
    layers: &[&Layer],
    directories: &[String],
) -> Vec<Option<Vec<String>>> {
    if directories.len() < PARALLEL_DIRECTORY_THRESHOLD {
        return directories
            .iter()
            .map(|child| descend_untracked(root, indexed, layers, child))
            .collect();
    }
    directories
        .par_iter()
        .map(|child| descend_untracked(root, indexed, layers, child))
        .collect()
}

fn descend_untracked(
    root: &Path,
    indexed: &FxHashSet<&str>,
    inherited: &[&Layer],
    relative: &str,
) -> Option<Vec<String>> {
    let directory = if relative.is_empty() {
        root.to_path_buf()
    } else {
        root.join(relative)
    };
    let scan = read_entries(&directory, relative, indexed)?;
    if scan.nested && !relative.is_empty() && is_nested_repository(&directory) {
        return None;
    }
    let local = scan
        .has_ignore
        .then(|| Layer::load(relative, &directory.join(IGNORE_FILE)))
        .flatten();
    let mut layers = inherited.to_vec();
    layers.extend(local.as_ref());
    let (mut files, directories) = split_children(&layers, relative, scan.children);
    let descendants = descend_all(root, indexed, &layers, &directories);
    append_descendants(&mut files, directories, descendants, indexed);
    Some(files)
}

fn append_descendants(
    files: &mut Vec<String>,
    directories: Vec<String>,
    descendants: Vec<Option<Vec<String>>>,
    indexed: &FxHashSet<&str>,
) {
    for (child, found) in directories.into_iter().zip(descendants) {
        match found {
            Some(found) => files.extend(found),
            None if !indexed.contains(child.as_str()) => files.push(format!("{child}{DIRECTORY_SEPARATOR}")),
            None => {}
        }
    }
}

pub(crate) fn native_untracked(
    repository: &Repository,
    indexed: &[String],
    layers: &[Layer],
    prefix: &str,
    targets: &[String],
) -> Vec<String> {
    let indexed_names: FxHashSet<&str> = indexed.iter().map(String::as_str).collect();
    let active: Vec<&Layer> = layers.iter().collect();
    let mut files = descend_untracked(repository.worktree(), &indexed_names, &active, prefix).unwrap_or_default();
    files.sort_unstable();
    files
        .iter()
        .filter_map(|name| without_prefix(name, prefix))
        .filter(|relative| native_selected(relative, targets))
        .map(str::to_string)
        .collect()
}
