use std::path::{Path, PathBuf};

use rustc_hash::FxHashMap;

use crate::imports::edges::realpath;
use crate::imports::paths::{dirname, join_entry};
pub use crate::imports::paths::{normalize_dir, parent_dir};

pub const GIT_ENTRY: &str = ".git";
pub const PROJECT_MARKERS: &[&str] = &[
    "pristine.toml",
    "pyproject.toml",
    "package.json",
    "Makefile",
    "Cargo.toml",
    "go.mod",
];

#[derive(Debug, Default)]
pub struct RootCaches {
    pub git_roots: FxHashMap<String, Option<String>>,
    pub markers: FxHashMap<String, bool>,
    pub scope_roots: FxHashMap<String, Option<String>>,
    pub manifest_roots: FxHashMap<(String, String), String>,
    pub real_dirs: FxHashMap<String, String>,
}

impl RootCaches {
    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

fn cached<K: std::hash::Hash + Eq, V: Clone>(map: &FxHashMap<K, V>, key: &K) -> Option<V> {
    map.get(key).cloned()
}

fn git_root_str(directory: &str, mut caches: Option<&mut RootCaches>) -> Option<String> {
    let mut current = normalize_dir(directory);
    let mut visited = Vec::new();
    let found = loop {
        let cached = caches
            .as_deref_mut()
            .and_then(|cache| cached(&cache.git_roots, &current));
        if let Some(cached) = cached {
            break cached;
        }
        visited.push(current.clone());
        if Path::new(&join_entry(&current, GIT_ENTRY)).exists() {
            break Some(current.clone());
        }
        let parent = parent_dir(&current);
        if parent == current {
            break None;
        }
        current = parent;
    };
    if let Some(cache) = caches {
        for directory in visited {
            cache.git_roots.insert(directory, found.clone());
        }
    }
    found
}

fn has_project_marker(directory: &str, mut caches: Option<&mut RootCaches>) -> bool {
    if let Some(cached) = caches.as_deref_mut().and_then(|cache| cache.markers.get(directory)) {
        return *cached;
    }
    let found = PROJECT_MARKERS
        .iter()
        .any(|marker| Path::new(&join_entry(directory, marker)).is_file());
    if let Some(cache) = caches {
        cache.markers.insert(directory.to_string(), found);
    }
    found
}

fn outermost_marker_root(start: &str, git_root: &str, mut caches: Option<&mut RootCaches>) -> String {
    let mut outermost: Option<String> = None;
    let mut current = start.to_string();
    while current != git_root {
        if has_project_marker(&current, caches.as_deref_mut()) {
            outermost = Some(current.clone());
        }
        let parent = parent_dir(&current);
        if parent == current {
            break;
        }
        current = parent;
    }
    outermost.unwrap_or_else(|| git_root.to_string())
}

pub fn repository_root_with(directory: &Path, caches: Option<&mut RootCaches>) -> Option<PathBuf> {
    git_root_str(directory.to_string_lossy().as_ref(), caches).map(PathBuf::from)
}

pub fn repository_root(directory: &Path) -> Option<PathBuf> {
    repository_root_with(directory, None)
}

fn git_scope_root(git_root: String, caches: &mut Option<&mut RootCaches>) -> Option<String> {
    if let Some(cache) = caches.as_deref_mut() {
        let entry = cache.scope_roots.entry(git_root.clone());
        let value = entry.or_insert_with(|| Some(git_root.clone()));
        return Some(value.get_or_insert_with(|| git_root.clone()).clone());
    }
    Some(git_root)
}

fn scope_result(start: &str, git_root: Option<String>, caches: &mut Option<&mut RootCaches>) -> Option<String> {
    let git_root = git_root?;
    if has_project_marker(&git_root, caches.as_deref_mut()) {
        git_scope_root(git_root, caches)
    } else {
        Some(outermost_marker_root(start, &git_root, caches.as_deref_mut()))
    }
}

pub fn project_scope_root_str_with(directory: &str, mut caches: Option<&mut RootCaches>) -> Option<String> {
    let start = normalize_dir(directory);
    let cached = caches
        .as_deref_mut()
        .and_then(|cache| cached(&cache.scope_roots, &start));
    if let Some(cached) = cached {
        return cached;
    }
    let git_root = git_root_str(&start, caches.as_deref_mut());
    let result = scope_result(&start, git_root, &mut caches);
    if let Some(cache) = caches {
        cache.scope_roots.insert(start, result.clone());
    }
    result
}

pub fn project_scope_root_str(directory: &str) -> Option<String> {
    project_scope_root_str_with(directory, None)
}

pub fn project_scope_root(directory: &Path) -> Option<PathBuf> {
    project_scope_root_str(directory.to_string_lossy().as_ref()).map(PathBuf::from)
}
fn resolved_parent(path: &str, caches: Option<&mut RootCaches>) -> String {
    let is_regular = std::fs::symlink_metadata(path).is_ok_and(|meta| !meta.file_type().is_symlink());
    if !is_regular {
        return dirname(&realpath(path)).to_string();
    }
    let parent = dirname(path);
    let parent = if parent.is_empty() { "." } else { parent };
    if let Some(cache) = caches {
        let entry = cache.real_dirs.entry(parent.to_string());
        return entry.or_insert_with(|| realpath(parent)).clone();
    }
    realpath(parent)
}

fn is_manifest_boundary(current: &str, parent: &str, manifests: &[&str]) -> bool {
    parent == current
        || manifests
            .iter()
            .any(|name| Path::new(&join_entry(current, name)).is_file())
        || Path::new(&join_entry(current, GIT_ENTRY)).exists()
}

fn manifest_root_str(directory: &str, manifests: &[&str], mut caches: Option<&mut RootCaches>) -> String {
    let key = manifests.join("\u{0}");
    let mut current = normalize_dir(directory);
    let mut visited = Vec::new();
    let found = loop {
        let cache_key = (current.clone(), key.clone());
        let cached = caches
            .as_deref_mut()
            .and_then(|cache| cached(&cache.manifest_roots, &cache_key));
        if let Some(cached) = cached {
            break cached;
        }
        visited.push(current.clone());
        let parent = parent_dir(&current);
        if is_manifest_boundary(&current, &parent, manifests) {
            break current.clone();
        }
        current = parent;
    };
    if let Some(cache) = caches {
        for directory in visited {
            cache.manifest_roots.insert((directory, key.clone()), found.clone());
        }
    }
    found
}

pub fn nearest_manifest_root_with(path: &str, manifests: &[&str], mut caches: Option<&mut RootCaches>) -> String {
    let parent = resolved_parent(path, caches.as_deref_mut());
    manifest_root_str(&parent, manifests, caches)
}

pub fn nearest_manifest_root(path: &str, manifests: &[&str]) -> String {
    nearest_manifest_root_with(path, manifests, None)
}
