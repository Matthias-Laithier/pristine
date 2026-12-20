use std::cell::RefCell;
use std::fs;

use rustc_hash::FxHashMap;

use super::ops::{current_dir, dirname, is_symlink, join_path, rpartition};

type Seen = FxHashMap<String, Option<String>>;

enum Part {
    Name(String),
    Resolved(String),
}

fn parent_path(path: &str) -> String {
    match path.rfind('/') {
        Some(0) | None => "/".to_string(),
        Some(index) => path[..index].to_string(),
    }
}

fn child_path(path: &str, name: &str) -> String {
    if path == "/" {
        format!("/{name}")
    } else {
        format!("{path}/{name}")
    }
}

fn resolve_link(path: &mut String, newpath: String, rest: &mut Vec<Part>, seen: &mut Seen) {
    if let Some(cached) = seen.get(&newpath).cloned() {
        *path = cached.unwrap_or(newpath);
        return;
    }
    let Ok(target) = fs::read_link(&newpath) else {
        *path = newpath;
        return;
    };
    let target = target.to_string_lossy();
    if target.starts_with('/') {
        *path = "/".to_string();
    }
    seen.insert(newpath.clone(), None);
    rest.push(Part::Resolved(newpath));
    rest.extend(target.split('/').rev().map(|part| Part::Name(part.to_string())));
}

fn resolve_name(path: &mut String, name: String, rest: &mut Vec<Part>, seen: &mut Seen) {
    if name.is_empty() || name == "." {
        return;
    }
    if name == ".." {
        *path = parent_path(path);
        return;
    }
    let newpath = child_path(path, &name);
    if !is_symlink(&newpath) {
        *path = newpath;
        return;
    }
    resolve_link(path, newpath, rest, seen);
}

fn canonical_string(path: std::path::PathBuf) -> String {
    path.into_os_string()
        .into_string()
        .unwrap_or_else(|raw| raw.to_string_lossy().into_owned())
}

fn realpath_walk(filename: &str) -> String {
    let mut rest: Vec<Part> = filename
        .trim_end_matches('/')
        .split('/')
        .rev()
        .map(|part| Part::Name(part.to_string()))
        .collect();
    let mut path = if filename.starts_with('/') {
        "/".to_string()
    } else {
        current_dir()
    };
    let mut seen = Seen::default();
    while let Some(part) = rest.pop() {
        match part {
            Part::Name(name) => resolve_name(&mut path, name, &mut rest, &mut seen),
            Part::Resolved(link) => {
                seen.insert(link, Some(path.clone()));
            }
        }
    }
    path
}

pub fn realpath(filename: &str) -> String {
    if !filename.is_empty()
        && let Ok(resolved) = fs::canonicalize(filename)
    {
        return canonical_string(resolved);
    }
    realpath_walk(filename)
}

fn resolve_child(directory: &str, name: &str) -> String {
    if name == ".." {
        return dirname(directory).to_string();
    }
    if name.is_empty() || name == "." {
        return directory.to_string();
    }
    let candidate = format!("{}/{}", directory.trim_end_matches('/'), name);
    if is_symlink(&candidate) {
        realpath(&candidate)
    } else {
        candidate
    }
}

#[derive(Debug, Clone, Default)]
pub struct PathResolver {
    directories: RefCell<FxHashMap<String, String>>,
    cache_ancestors: bool,
}

impl PathResolver {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_cache_ancestors() -> Self {
        Self {
            cache_ancestors: true,
            ..Self::default()
        }
    }

    pub fn canonical(cwd: &str) -> Self {
        let resolver = Self::with_cache_ancestors();
        resolver.cache(cwd.to_string(), cwd.to_string());
        resolver
    }

    fn cached(&self, directory: &str) -> Option<String> {
        self.directories.borrow().get(directory).cloned()
    }

    fn cache(&self, directory: String, real: String) -> String {
        self.directories.borrow_mut().insert(directory, real.clone());
        real
    }

    fn ancestor_base(&self, directory: &str) -> (String, Vec<(String, String)>) {
        let mut pending = Vec::new();
        let mut current = directory.to_string();
        loop {
            if let Some(real) = self.cached(&current) {
                return (real, pending);
            }
            let (parent, separator, name) = rpartition(&current, '/');
            if name.is_empty() || separator.is_empty() {
                let real = realpath(&current);
                return (self.cache(current, real), pending);
            }
            pending.push((current.clone(), name.to_string()));
            current = if parent.is_empty() {
                separator.to_string()
            } else {
                parent.to_string()
            };
        }
    }

    pub fn resolve_dir(&self, directory: &str) -> String {
        if let Some(real) = self.cached(directory) {
            return real;
        }
        if !self.cache_ancestors {
            let real = realpath(directory);
            return self.cache(directory.to_string(), real);
        }
        let (mut real, pending) = self.ancestor_base(directory);
        for (path, name) in pending.into_iter().rev() {
            real = self.cache(path, resolve_child(&real, &name));
        }
        real
    }

    pub(crate) fn candidate(&self, location: &str) -> String {
        let (directory, separator, name) = rpartition(location, '/');
        let base = self.resolve_dir(if directory.is_empty() { separator } else { directory });
        if base == directory && directory != separator {
            location.to_string()
        } else {
            join_path(&base, name)
        }
    }
}
