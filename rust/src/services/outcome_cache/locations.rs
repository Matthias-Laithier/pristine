use std::ffi::OsString;
use std::fs;
use std::path::{Component, Path, PathBuf};

use crate::files::git::repository_root;

pub const CACHE_DIRECTORY: &str = ".pristine_cache";

pub fn cache_directory(repository_root: &Path) -> PathBuf {
    cache_directory_with_override(repository_root, std::env::var_os("PRISTINE_CACHE_DIR"))
}

pub fn cache_directory_with_override(root: &Path, configured: Option<OsString>) -> PathBuf {
    configured
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join(CACHE_DIRECTORY))
}

pub fn target_root_for_paths(paths: &[PathBuf]) -> Option<PathBuf> {
    target_root_for_paths_with_override(paths, std::env::var_os("PRISTINE_CACHE_DIR"))
}

pub fn target_root_for_paths_with_override(paths: &[PathBuf], configured: Option<OsString>) -> Option<PathBuf> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let canonical_cwd = normalize_path(&cwd);
    let has_override = configured.is_some_and(|value| !value.is_empty());
    let target_dirs = existing_target_dirs(paths, &canonical_cwd)?;
    if let Some(repo) = shared_repository_root(&target_dirs) {
        return Some(repo);
    }
    let any_repo = target_dirs.iter().any(|dir| repository_root(dir).is_some());
    if any_repo && !has_override {
        return None;
    }
    let common = common_path(&target_dirs)?;
    if has_override || target_dirs.iter().any(|dir| dir == &common) || common.starts_with(&canonical_cwd) {
        Some(common)
    } else {
        None
    }
}

pub(super) fn partitioned_store_name(canonical_cwd: &Path, canonical_root: &Path) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"pristine-outcome-cache-partition-v1\0");
    hasher.update(canonical_cwd.to_string_lossy().as_bytes());
    hasher.update(b"\0");
    hasher.update(canonical_root.to_string_lossy().as_bytes());
    let hex = hasher.finalize().to_hex();
    format!("outcomes-{}.bin", &hex[..16])
}

fn existing_target_dirs(paths: &[PathBuf], canonical_cwd: &Path) -> Option<Vec<PathBuf>> {
    if paths.is_empty() {
        return Some(vec![canonical_cwd.to_path_buf()]);
    }
    let dirs: Vec<PathBuf> = paths
        .iter()
        .filter_map(|path| existing_dir(canonical_cwd, path))
        .collect();
    (!dirs.is_empty()).then_some(dirs)
}

fn existing_dir(cwd: &Path, path: &Path) -> Option<PathBuf> {
    let full = if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    };
    let canonical = fs::canonicalize(&full).ok()?;
    if canonical.is_dir() {
        Some(canonical)
    } else {
        canonical.parent().map(Path::to_path_buf)
    }
}

fn shared_repository_root(target_dirs: &[PathBuf]) -> Option<PathBuf> {
    let first = repository_root(target_dirs.first()?)?;
    let first_canonical = normalize_path(&first);
    for dir in &target_dirs[1..] {
        let repo = repository_root(dir)?;
        if normalize_path(&repo) != first_canonical {
            return None;
        }
    }
    Some(first_canonical)
}

fn normalize_path(path: &Path) -> PathBuf {
    if let Ok(canonical) = fs::canonicalize(path) {
        return canonical;
    }
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

fn common_path(paths: &[PathBuf]) -> Option<PathBuf> {
    let first = paths.first()?;
    let mut prefix: Vec<Component<'_>> = first.components().collect();
    for path in &paths[1..] {
        let matched = prefix
            .iter()
            .zip(path.components())
            .take_while(|(left, right)| **left == *right)
            .count();
        prefix.truncate(matched);
    }
    (!prefix.is_empty()).then(|| prefix.into_iter().collect())
}
