use std::env;
use std::fs;
use std::path::{Component, Path, PathBuf};

use crate::files::path_roles::{CACHE_DIRECTORIES, VENDORED_DIRECTORIES, holds_test_material};

pub(crate) fn path_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

pub(crate) fn realpath(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| absolute_lexical(path))
}

pub fn scope_relative(path: &str, root: &str) -> String {
    let resolved = path_text(&realpath(Path::new(path)));
    if resolved == root {
        return ".".to_string();
    }
    let prefix = format!("{}/", root.trim_end_matches('/'));
    resolved.strip_prefix(&prefix).unwrap_or(&resolved).to_string()
}

pub fn workspace_root(paths: &[PathBuf]) -> PathBuf {
    let anchor = paths
        .iter()
        .find(|path| path.exists())
        .map_or_else(|| PathBuf::from("."), |path| anchor_directory(path));
    let resolved = realpath(&anchor);
    if let Some(root) = repository_root(&resolved) {
        return root;
    }
    let cwd = realpath(&current_dir());
    if resolved == cwd || resolved.starts_with(&cwd) {
        PathBuf::from(".")
    } else {
        anchor
    }
}

fn anchor_directory(path: &Path) -> PathBuf {
    if path.is_dir() {
        path.to_path_buf()
    } else {
        path.parent().unwrap_or(Path::new(".")).to_path_buf()
    }
}

fn current_dir() -> PathBuf {
    env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn repository_root(directory: &Path) -> Option<PathBuf> {
    let resolved = realpath(directory);
    let anchor = if resolved.is_dir() {
        resolved
    } else {
        resolved.parent()?.to_path_buf()
    };
    anchor
        .ancestors()
        .find(|folder| folder.join(".git").exists())
        .map(Path::to_path_buf)
}

fn absolute_lexical(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        current_dir().join(path)
    };
    let mut cleaned = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                cleaned.pop();
            }
            other => cleaned.push(other.as_os_str()),
        };
    }
    cleaned
}

pub(crate) fn posix_parts(path: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    if path.starts_with('/') {
        parts.push("/");
    }
    parts.extend(path.split('/').filter(|part| !part.is_empty() && *part != "."));
    parts
}

pub(crate) fn posix_parent(path: &str) -> String {
    let mut parts = posix_parts(path);
    if parts.pop().is_none() || parts.is_empty() {
        return if path.starts_with('/') { "/" } else { "." }.to_string();
    }
    if parts[0] != "/" {
        return parts.join("/");
    }
    if parts.len() == 1 {
        "/".to_string()
    } else {
        format!("/{}", parts[1..].join("/"))
    }
}

pub(crate) fn posix_name(path: &str) -> &str {
    match posix_parts(path).last().copied() {
        Some("/") | None => "",
        Some(name) => name,
    }
}

pub(crate) fn display_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let prefix = if raw.starts_with("//") && !raw.starts_with("///") {
        "//"
    } else if raw.starts_with('/') {
        "/"
    } else {
        ""
    };
    let parts: Vec<&str> = raw.split('/').filter(|part| !part.is_empty() && *part != ".").collect();
    if parts.is_empty() {
        return if prefix.is_empty() { "." } else { prefix }.to_string();
    }
    format!("{prefix}{}", parts.join("/"))
}

pub(crate) fn is_inspected_dir(name: &str) -> bool {
    !name.starts_with('.')
        && !VENDORED_DIRECTORIES.contains(name)
        && !CACHE_DIRECTORIES.contains(name)
        && !holds_test_material(name)
}
