use std::path::Path;

use rayon::prelude::*;
use rustc_hash::FxHashSet;

use crate::imports::edges::{cwd_realpath, realpath};
use crate::imports::repository::files::{
    CACHE_DIRECTORIES, UNIGNORED_FILES, VENDORED_DIRECTORIES, ls_files, path_suffix,
};
use crate::imports::repository::roots::{RootCaches, project_scope_root_str_with};

use super::{COMPARED_SUFFIXES, RUST_SUFFIX};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Suffixes {
    Compared,
    Clones { rust: bool },
}

impl Suffixes {
    pub(crate) fn clones(paths: &[String]) -> Self {
        Self::Clones {
            rust: paths.iter().any(|path| rust_in_scope(path)),
        }
    }

    pub(crate) fn matches(self, name: &str) -> bool {
        let suffix = path_suffix(name);
        COMPARED_SUFFIXES.contains(&suffix) || (self.includes_rust() && suffix == RUST_SUFFIX)
    }

    pub(super) fn key(self) -> u8 {
        match self {
            Self::Compared => 0,
            Self::Clones { rust: false } => 1,
            Self::Clones { rust: true } => 2,
        }
    }

    fn includes_rust(self) -> bool {
        matches!(self, Self::Clones { rust: true })
    }
}

fn rust_in_scope(path: &str) -> bool {
    let suffix = path_suffix(path);
    suffix == RUST_SUFFIX || !COMPARED_SUFFIXES.contains(&suffix)
}

pub(super) struct ProbePath {
    relative: String,
    probe: String,
}

struct RootView<'a> {
    root: &'a str,
    resolved: String,
    current: &'a str,
    prefix: String,
    same_root: bool,
    relative_probe: bool,
}

impl RootView<'_> {
    fn probe(&self, name: String) -> ProbePath {
        let resolved = format!("{}/{name}", self.resolved);
        let relative = if self.same_root {
            name.clone()
        } else if resolved == self.current {
            String::from(".")
        } else {
            resolved.strip_prefix(&self.prefix).unwrap_or(&resolved).to_string()
        };
        let probe = if self.relative_probe {
            name
        } else {
            format!("{}/{name}", self.root)
        };
        ProbePath { relative, probe }
    }
}

pub(super) fn listing_candidates(root: &str, current: &str, suffixes: Suffixes) -> Vec<ProbePath> {
    let Some(names) = ls_files(Path::new(root), UNIGNORED_FILES) else {
        return Vec::new();
    };
    let resolved = realpath(root);
    let view = RootView {
        root,
        same_root: resolved == current,
        resolved,
        current,
        prefix: format!("{}/", current.trim_end_matches('/')),
        relative_probe: root == current && current == cwd_realpath(),
    };
    names
        .into_iter()
        .filter(|name| suffixes.matches(name) && directory_kept(name))
        .map(|name| view.probe(name))
        .collect()
}

pub(super) fn existing(candidates: Vec<ProbePath>, inspected: &FxHashSet<&str>) -> Vec<String> {
    candidates
        .into_par_iter()
        .filter(|candidate| inspected.contains(candidate.relative.as_str()) || is_file(&candidate.probe))
        .map(|candidate| candidate.relative)
        .collect()
}

fn is_file(probe: &str) -> bool {
    let Ok(metadata) = std::fs::symlink_metadata(probe) else {
        return false;
    };
    let file_type = metadata.file_type();
    file_type.is_file() || (file_type.is_symlink() && Path::new(probe).is_file())
}

pub(super) fn directory_kept(name: &str) -> bool {
    name.rsplit_once('/').is_none_or(|(directory, _)| {
        directory
            .split('/')
            .all(|component| !VENDORED_DIRECTORIES.contains(&component) && !CACHE_DIRECTORIES.contains(&component))
    })
}

pub(super) fn roots_for(paths: &[String], current: &str) -> FxHashSet<String> {
    let base = current.trim_end_matches('/');
    let mut caches = RootCaches::default();
    paths
        .iter()
        .map(|path| parent_of(path))
        .filter_map(|directory| resolve_root(&directory, current, base, &mut caches))
        .collect()
}

pub(super) fn path_spellings<'p>(paths: &'p [String], current: &str) -> (FxHashSet<&'p str>, FxHashSet<&'p str>) {
    let prefix = format!("{}/", current.trim_end_matches('/'));
    let mut written = FxHashSet::with_capacity_and_hasher(paths.len(), Default::default());
    let mut relative = FxHashSet::with_capacity_and_hasher(paths.len(), Default::default());
    for path in paths {
        written.insert(path.as_str());
        relative.insert(path.strip_prefix(&prefix).unwrap_or(path));
    }
    (written, relative)
}

fn parent_of(path: &str) -> String {
    match path.rfind('/') {
        Some(0) => String::from("/"),
        Some(slash) => path[..slash].to_string(),
        None => String::new(),
    }
}

fn resolve_root(directory: &str, current: &str, base: &str, caches: &mut RootCaches) -> Option<String> {
    let directory = if directory.is_empty() {
        current.to_string()
    } else if directory.starts_with('/') {
        directory.to_string()
    } else {
        format!("{base}/{directory}")
    };
    project_scope_root_str_with(&directory, Some(caches))
}
