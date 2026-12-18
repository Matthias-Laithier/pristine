use std::rc::Rc;

use rayon::prelude::*;
use rustc_hash::FxHashMap;

use crate::checks::core::placement::common::disk_path;
use crate::files::path_roles::RESULT_CACHE_DIRECTORY;

use super::status::is_code_name;

pub(super) struct DirectoryEntry {
    pub(super) name: String,
    pub(super) is_dir: bool,
    pub(super) is_file: bool,
}

#[derive(Default)]
pub(super) struct DirectoryCache {
    entries: FxHashMap<String, Option<Rc<Vec<DirectoryEntry>>>>,
    mergeable: FxHashMap<String, bool>,
}

pub(super) fn is_file_at(base: &str, path: &str) -> bool {
    let path = disk_path(base, path);
    let Ok(metadata) = std::fs::symlink_metadata(&path) else {
        return false;
    };
    let file_type = metadata.file_type();
    file_type.is_file() || (file_type.is_symlink() && path.is_file())
}

fn directory_entry(entry: std::fs::DirEntry) -> DirectoryEntry {
    let path = entry.path();
    let (is_dir, is_file) = match entry.file_type() {
        Ok(kind) if kind.is_symlink() => (path.is_dir(), path.is_file()),
        Ok(kind) => (kind.is_dir(), kind.is_file()),
        Err(_) => (path.is_dir(), path.is_file()),
    };
    DirectoryEntry {
        name: entry.file_name().to_string_lossy().into_owned(),
        is_dir,
        is_file,
    }
}

pub(super) fn read_directory(base: &str, directory: &str) -> Option<Vec<DirectoryEntry>> {
    std::fs::read_dir(disk_path(base, directory))
        .ok()
        .map(|entries| entries.flatten().map(directory_entry).collect())
}

fn mergeable_entries(entries: &[DirectoryEntry]) -> bool {
    let mut directories = 0;
    let mut code = 0;
    for entry in entries {
        if matches!(entry.name.as_str(), "__pycache__" | RESULT_CACHE_DIRECTORY) {
            continue;
        }
        directories += usize::from(entry.is_dir);
        code += usize::from(entry.is_file && is_code_name(&entry.name));
    }
    directories <= code
}

impl DirectoryCache {
    pub(super) fn read(&mut self, base: &str, directory: &str) -> Option<Rc<Vec<DirectoryEntry>>> {
        let key = if directory.is_empty() { "." } else { directory };
        if let Some(entries) = self.entries.get(key) {
            return entries.clone();
        }
        let found = read_directory(base, key).map(Rc::new);
        self.entries.insert(key.to_string(), found.clone());
        found
    }

    pub(super) fn insert(&mut self, key: String, entries: Option<Vec<DirectoryEntry>>) {
        self.entries.insert(key, entries.map(Rc::new));
    }

    pub(super) fn can_merge(&mut self, base: &str, parent: &str) -> bool {
        if let Some(cached) = self.mergeable.get(parent) {
            return *cached;
        }
        let directory = if parent.is_empty() { "." } else { parent };
        let result = self
            .read(base, directory)
            .is_none_or(|entries| mergeable_entries(&entries));
        self.mergeable.insert(parent.to_string(), result);
        result
    }

    pub(super) fn preload<'a>(&mut self, base: &str, directories: impl IntoIterator<Item = &'a str>) {
        let mut missing: Vec<&str> = directories
            .into_iter()
            .map(|directory| if directory.is_empty() { "." } else { directory })
            .filter(|directory| !self.entries.contains_key(*directory))
            .collect();
        missing.sort_unstable();
        missing.dedup();
        if missing.is_empty() {
            return;
        }
        let loaded: Vec<(String, Option<Vec<DirectoryEntry>>)> = missing
            .into_par_iter()
            .map(|directory| (directory.to_string(), read_directory(base, directory)))
            .collect();
        for (key, entries) in loaded {
            self.insert(key, entries);
        }
    }
}
