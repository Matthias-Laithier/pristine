//! File reading shared by the clone and duplicate-type checks.

use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::files::classification::is_generated;
use crate::imports::edges::{cwd_realpath, realpath};
use crate::imports::repository::files::{
    CACHE_DIRECTORIES, UNIGNORED_FILES, VENDORED_DIRECTORIES, ls_files, path_suffix,
};
use crate::imports::repository::graph::current_session;
use crate::imports::repository::roots::{RootCaches, project_scope_root_str_with};

use super::compared::COMPARED_SUFFIXES;

pub const GENERATED_HEADER_BYTES: usize = 8192;

/// Reads a file as lossy UTF-8, matching `open(..., errors="replace")`.
pub fn read_text(path: &str) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    Some(match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => String::from_utf8_lossy(error.as_bytes()).into_owned(),
    })
}

/// True when the first [`GENERATED_HEADER_BYTES`] of the file carry a
/// generated-file marker, mirroring `has_generated_header` in
/// `function_clones/scripts.py`.
pub fn has_generated_header(path: &str) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    let size = usize::try_from(metadata.len()).unwrap_or(usize::MAX);
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut raw = vec![0u8; GENERATED_HEADER_BYTES];
    let Ok(read) = file.read(&mut raw) else {
        return false;
    };
    raw.truncate(read);
    if read < size {
        match raw.iter().rposition(|byte| *byte == b'\n') {
            Some(boundary) => raw.truncate(boundary + 1),
            None => return false,
        }
    }
    is_generated(&String::from_utf8_lossy(&raw))
}

type ExpansionKey = (usize, String, Vec<String>);
static EXPANSION_CACHE: OnceLock<Mutex<FxHashMap<ExpansionKey, Arc<Vec<String>>>>> = OnceLock::new();

/// Repository files shared by all three checks during one path-check session.
pub fn expand_compared_files(paths: &[String]) -> Arc<Vec<String>> {
    let Some(session) = current_session() else {
        return Arc::new(expand_compared_uncached(paths, &cwd_realpath()));
    };
    let current = cwd_realpath();
    let key = (session, current.clone(), paths.to_vec());
    let mut cache = EXPANSION_CACHE
        .get_or_init(|| Mutex::new(FxHashMap::default()))
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    cache.retain(|(id, _, _), _| *id >= session);
    if let Some(cached) = cache.get(&key) {
        return cached.clone();
    }
    let expanded = Arc::new(expand_compared_uncached(paths, &current));
    cache.insert(key, expanded.clone());
    expanded
}

struct ProbePath {
    relative: String,
    probe: String,
}

fn directory_kept(name: &str) -> bool {
    name.rsplit_once('/').is_none_or(|(directory, _)| {
        directory
            .split('/')
            .all(|component| !VENDORED_DIRECTORIES.contains(&component) && !CACHE_DIRECTORIES.contains(&component))
    })
}

fn relative_path(name: &str, resolved_root: &str, current: &str, prefix: &str) -> String {
    let resolved = format!("{resolved_root}/{name}");
    if resolved == current {
        String::from(".")
    } else {
        resolved.strip_prefix(prefix).unwrap_or(&resolved).to_string()
    }
}

fn listing_candidates(root: &str, current: &str) -> Vec<ProbePath> {
    let resolved_root = realpath(root);
    let same_root = resolved_root == current;
    let use_relative_probe = same_root && root == current && current == cwd_realpath();
    let prefix = format!("{}/", current.trim_end_matches('/'));
    let Some(names) = ls_files(Path::new(root), UNIGNORED_FILES) else {
        return Vec::new();
    };
    names
        .into_iter()
        .filter(|name| COMPARED_SUFFIXES.contains(&path_suffix(name)) && directory_kept(name))
        .map(|name| {
            let relative = if same_root {
                name.clone()
            } else {
                relative_path(&name, &resolved_root, current, &prefix)
            };
            let probe = if use_relative_probe {
                name.clone()
            } else {
                format!("{root}/{name}")
            };
            ProbePath { relative, probe }
        })
        .collect()
}

fn is_file(probe: &str) -> bool {
    let Ok(metadata) = std::fs::symlink_metadata(probe) else {
        return false;
    };
    let file_type = metadata.file_type();
    file_type.is_file() || (file_type.is_symlink() && Path::new(probe).is_file())
}

fn expand_compared_uncached(paths: &[String], current: &str) -> Vec<String> {
    let mut directories = FxHashSet::default();
    for path in paths {
        match path.rfind('/') {
            Some(0) => {
                directories.insert(String::from("/"));
            }
            Some(slash) => {
                directories.insert(path[..slash].to_string());
            }
            None => {
                directories.insert(String::new());
            }
        }
    }
    let base = current.trim_end_matches('/');
    let mut root_caches = RootCaches::default();
    let roots: FxHashSet<String> = directories
        .into_iter()
        .filter_map(|directory| {
            let directory = if directory.is_empty() {
                current.to_string()
            } else if directory.starts_with('/') {
                directory
            } else {
                format!("{base}/{directory}")
            };
            project_scope_root_str_with(&directory, Some(&mut root_caches))
        })
        .collect();
    let candidates: Vec<ProbePath> = roots
        .iter()
        .flat_map(|root| listing_candidates(root, current))
        .collect();
    let present: Vec<bool> = candidates
        .par_iter()
        .map(|candidate| is_file(&candidate.probe))
        .collect();
    let mut all: Vec<String> = paths
        .iter()
        .filter(|path| COMPARED_SUFFIXES.contains(&path_suffix(path)))
        .cloned()
        .chain(
            candidates
                .into_iter()
                .zip(present)
                .filter(|(_, present)| *present)
                .map(|(candidate, _)| candidate.relative),
        )
        .collect();
    all.sort_unstable();
    all.dedup();
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct TempFile(PathBuf);

    impl TempFile {
        fn new(label: &str, content: &[u8]) -> Self {
            static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let unique = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("pristine-clones-io-{label}-{}-{unique}", std::process::id()));
            std::fs::write(&path, content).expect("write fixture");
            Self(path)
        }

        fn text(&self) -> String {
            self.0.to_string_lossy().into_owned()
        }
    }

    impl Drop for TempFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    #[test]
    fn reads_lossy_text() {
        let file = TempFile::new("lossy", b"alpha\n\xff beta\n");
        assert!(read_text(&file.text()).expect("text").contains('\u{fffd}'));
        assert!(read_text("/definitely/missing/file.py").is_none());
    }

    #[test]
    fn generated_headers_only_match_the_first_marker_lines() {
        let generated = TempFile::new("generated", b"// @generated by protoc\nvalue\n");
        assert!(has_generated_header(&generated.text()));
        let plain = TempFile::new("plain", b"value = 1\n");
        assert!(!has_generated_header(&plain.text()));
        let mut late = String::new();
        for _ in 0..16 {
            late.push_str("value = 1\n");
        }
        late.push_str("// @generated\n");
        let late = TempFile::new("late", late.as_bytes());
        assert!(!has_generated_header(&late.text()));
    }
}
