use std::fs;
use std::path::{Path, PathBuf};

use rayon::prelude::*;

use crate::files::paths::{join_path, pure_path_string};

use super::listing::IGNORED_DIRECTORY_NAMES;

const PARALLEL_WALK_THRESHOLD: usize = 2;

enum Scanned {
    Directory(String),
    File(String),
    Skip,
}

fn classify_entry(base: &str, entry: &fs::DirEntry) -> Scanned {
    let name = entry.file_name();
    let name = name.to_string_lossy();
    let Ok(file_type) = entry.file_type() else {
        return Scanned::Skip;
    };
    if name.starts_with('.') {
        return Scanned::Skip;
    }
    if file_type.is_dir() && !IGNORED_DIRECTORY_NAMES.contains(name.as_ref()) {
        return Scanned::Directory(join_path(base, &name));
    }
    if file_type.is_file() {
        return Scanned::File(join_path(base, &name));
    }
    if !file_type.is_symlink() {
        return Scanned::Skip;
    }
    let path = join_path(base, &name);
    if fs::metadata(&path).is_ok_and(|metadata| metadata.is_file()) {
        Scanned::File(path)
    } else {
        Scanned::Skip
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
        match classify_entry(base, &entry) {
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
