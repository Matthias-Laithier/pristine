use std::env;
use std::fs;
use std::path::{Path, PathBuf};

pub(super) fn current_dir() -> PathBuf {
    env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

pub(super) fn path_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn absolute_lexical(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        current_dir().join(path)
    };
    absolute.components().fold(PathBuf::new(), |mut cleaned, component| {
        use std::path::Component;
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                cleaned.pop();
            }
            other => cleaned.push(other.as_os_str()),
        }
        cleaned
    })
}

pub(super) fn realpath(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| absolute_lexical(path))
}

pub(super) fn relative_to(resolved: &str, current: &str) -> String {
    if resolved == current {
        return ".".to_string();
    }
    let prefix = format!("{}/", current.trim_end_matches('/'));
    resolved.strip_prefix(&prefix).unwrap_or(resolved).to_string()
}

pub(super) fn directory_anchor(path: &Path) -> &Path {
    if path.is_dir() {
        path
    } else {
        path.parent().unwrap_or(path)
    }
}
