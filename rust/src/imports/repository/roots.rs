//! Repository, project-scope, and nearest-manifest root discovery with
//! optional per-session caches.

use std::path::{Path, PathBuf};

use rustc_hash::FxHashMap;

use crate::imports::edges::realpath;
use crate::imports::paths::dirname;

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
        self.git_roots.clear();
        self.markers.clear();
        self.scope_roots.clear();
        self.manifest_roots.clear();
        self.real_dirs.clear();
    }
}

pub fn normalize_dir(directory: &str) -> String {
    if directory.is_empty() || directory == "." {
        return String::from(".");
    }
    if directory.contains("//")
        || directory.contains("/./")
        || directory.contains("/../")
        || directory.ends_with('/')
        || directory.ends_with("/.")
        || directory.ends_with("/..")
    {
        return crate::imports::paths::normpath(directory);
    }
    directory.to_string()
}

pub fn parent_dir(directory: &str) -> String {
    if matches!(directory, "" | "." | "/") {
        return directory.to_string();
    }
    let parent = dirname(directory);
    if parent.is_empty() {
        String::from(".")
    } else {
        parent.to_string()
    }
}

fn join_entry(directory: &str, name: &str) -> String {
    if directory == "/" {
        format!("/{name}")
    } else if matches!(directory, "" | ".") {
        name.to_string()
    } else {
        format!("{directory}/{name}")
    }
}

fn git_root_str(directory: &str, caches: Option<&mut RootCaches>) -> Option<String> {
    let mut current = normalize_dir(directory);
    let mut visited: Vec<String> = Vec::new();
    let found: Option<String>;
    let mut caches = caches;
    loop {
        if let Some(cache) = caches.as_deref_mut() {
            if let Some(cached) = cache.git_roots.get(&current) {
                found = cached.clone();
                break;
            }
        }
        visited.push(current.clone());
        if Path::new(&join_entry(&current, GIT_ENTRY)).exists() {
            found = Some(current.clone());
            break;
        }
        let parent = parent_dir(&current);
        if parent == current {
            found = None;
            break;
        }
        current = parent;
    }
    if let Some(cache) = caches.as_deref_mut() {
        for directory in visited {
            cache.git_roots.insert(directory, found.clone());
        }
    }
    found
}

fn has_project_marker(directory: &str, caches: Option<&mut RootCaches>) -> bool {
    let mut caches = caches;
    if let Some(cache) = caches.as_deref_mut() {
        if let Some(cached) = cache.markers.get(directory) {
            return *cached;
        }
    }
    let found = PROJECT_MARKERS
        .iter()
        .any(|marker| Path::new(&join_entry(directory, marker)).is_file());
    if let Some(cache) = caches.as_deref_mut() {
        cache.markers.insert(directory.to_string(), found);
    }
    found
}

fn outermost_marker_root(start: &str, git_root: &str, caches: Option<&mut RootCaches>) -> PathBuf {
    let mut caches = caches;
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
    PathBuf::from(outermost.unwrap_or_else(|| git_root.to_string()))
}

pub fn repository_root_with(directory: &Path, mut caches: Option<&mut RootCaches>) -> Option<PathBuf> {
    git_root_str(directory.to_string_lossy().as_ref(), caches.as_deref_mut()).map(PathBuf::from)
}

pub fn repository_root(directory: &Path) -> Option<PathBuf> {
    repository_root_with(directory, None)
}

pub fn project_scope_root_str_with(directory: &str, mut caches: Option<&mut RootCaches>) -> Option<String> {
    let start = normalize_dir(directory);
    if let Some(cache) = caches.as_deref_mut() {
        if let Some(cached) = cache.scope_roots.get(&start) {
            return cached.clone();
        }
    }
    let git_root = git_root_str(&start, caches.as_deref_mut());
    let result = match git_root {
        None => None,
        Some(git_root) => {
            if has_project_marker(&git_root, caches.as_deref_mut()) {
                let cached = caches
                    .as_deref_mut()
                    .and_then(|cache| cache.scope_roots.get(&git_root).cloned())
                    .flatten();
                match cached {
                    Some(value) => Some(value),
                    None => {
                        let value = Some(git_root.clone());
                        if let Some(cache) = caches.as_deref_mut() {
                            cache.scope_roots.insert(git_root, value.clone());
                        }
                        value
                    }
                }
            } else {
                Some(
                    outermost_marker_root(&start, &git_root, caches.as_deref_mut())
                        .to_string_lossy()
                        .into_owned(),
                )
            }
        }
    };
    if let Some(cache) = caches.as_deref_mut() {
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

fn resolved_parent(path: &str, mut caches: Option<&mut RootCaches>) -> String {
    let is_regular = match std::fs::symlink_metadata(path) {
        Ok(meta) => !meta.file_type().is_symlink(),
        Err(_) => false,
    };
    if !is_regular {
        return dirname(&realpath(path)).to_string();
    }
    let parent = dirname(path);
    let parent = if parent.is_empty() { "." } else { parent };
    if let Some(cache) = caches.as_deref_mut() {
        if let Some(cached) = cache.real_dirs.get(parent) {
            return cached.clone();
        }
    }
    let resolved = realpath(parent);
    if let Some(cache) = caches.as_deref_mut() {
        cache.real_dirs.insert(parent.to_string(), resolved.clone());
    }
    resolved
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
    let mut visited: Vec<String> = Vec::new();
    let found: String;
    loop {
        if let Some(cache) = caches.as_deref_mut() {
            if let Some(cached) = cache.manifest_roots.get(&(current.clone(), key.clone())) {
                found = cached.clone();
                break;
            }
        }
        visited.push(current.clone());
        let parent = parent_dir(&current);
        if is_manifest_boundary(&current, &parent, manifests) {
            found = current.clone();
            break;
        }
        current = parent;
    }
    if let Some(cache) = caches.as_deref_mut() {
        for directory in visited {
            cache.manifest_roots.insert((directory, key.clone()), found.clone());
        }
    }
    found
}

pub fn nearest_manifest_root_with(path: &str, manifests: &[&str], mut caches: Option<&mut RootCaches>) -> String {
    let parent = resolved_parent(path, caches.as_deref_mut());
    manifest_root_str(&parent, manifests, caches.as_deref_mut())
}

pub fn nearest_manifest_root(path: &str, manifests: &[&str]) -> String {
    nearest_manifest_root_with(path, manifests, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let counter = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("pristine-roots-{}-{}-{}", std::process::id(), label, counter));
            std::fs::create_dir_all(&path).expect("temp dir");
            Self(path)
        }

        fn path(&self) -> String {
            std::fs::canonicalize(&self.0)
                .unwrap_or_else(|_| self.0.clone())
                .to_string_lossy()
                .into_owned()
        }

        fn touch(&self, name: &str) {
            let path = self.0.join(name);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("parents");
            }
            std::fs::write(path, "").expect("touch");
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn normalises_and_walks_parent_directories() {
        assert_eq!(normalize_dir(""), ".");
        assert_eq!(normalize_dir("a/./b"), "a/b");
        assert_eq!(parent_dir("a/b"), "a");
        assert_eq!(parent_dir("a"), ".");
        assert_eq!(parent_dir("/"), "/");
        assert_eq!(parent_dir("."), ".");
    }

    #[test]
    fn finds_git_root_upwards_and_caches_it() {
        let dir = TempDir::new("git");
        dir.touch(".git/config");
        dir.touch("src/deep/file.py");
        let nested = format!("{}/src/deep", dir.path());
        let mut caches = RootCaches::default();
        assert_eq!(
            repository_root_with(Path::new(&nested), Some(&mut caches)).map(|path| path.to_string_lossy().into_owned()),
            Some(dir.path())
        );
        assert_eq!(caches.git_roots.get(&nested), Some(&Some(dir.path())));
    }

    #[test]
    fn scope_root_prefers_project_marker_at_git_root() {
        let dir = TempDir::new("scope");
        dir.touch(".git/config");
        dir.touch("pyproject.toml");
        dir.touch("pkg/module.py");
        let nested = format!("{}/pkg", dir.path());
        assert_eq!(project_scope_root_str(&nested).as_deref(), Some(dir.path().as_str()));
    }

    #[test]
    fn scope_root_falls_back_to_outermost_marker() {
        let dir = TempDir::new("markers");
        dir.touch(".git/config");
        dir.touch("workspace/pyproject.toml");
        dir.touch("workspace/app/package.json");
        dir.touch("workspace/app/src/main.py");
        let nested = format!("{}/workspace/app", dir.path());
        let expected = format!("{}/workspace", dir.path());
        assert_eq!(project_scope_root_str(&nested).as_deref(), Some(expected.as_str()));
    }

    #[test]
    fn nearest_manifest_root_stops_at_manifest_or_git() {
        let dir = TempDir::new("manifest");
        dir.touch(".git/config");
        dir.touch("pkg/pyproject.toml");
        dir.touch("pkg/src/app.py");
        let file = format!("{}/pkg/src/app.py", dir.path());
        assert_eq!(
            nearest_manifest_root(&file, &["pyproject.toml"]),
            format!("{}/pkg", dir.path())
        );
        dir.touch("other/file.py");
        let other = format!("{}/other/file.py", dir.path());
        assert_eq!(nearest_manifest_root(&other, &["pyproject.toml"]), dir.path());
    }

    #[test]
    fn missing_git_root_returns_none() {
        let dir = TempDir::new("nogit");
        assert!(repository_root(&dir.0).is_none());
        assert!(project_scope_root(&dir.0).is_none());
    }
}
