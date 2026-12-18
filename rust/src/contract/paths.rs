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

fn directory_anchor(path: &Path) -> Option<&Path> {
    path.is_dir().then_some(path).or_else(|| path.parent())
}

fn repository_root(directory: &Path) -> Option<PathBuf> {
    let resolved = realpath(directory);
    directory_anchor(&resolved)?
        .ancestors()
        .find(|folder| folder.join(".git").exists())
        .map(Path::to_path_buf)
}

pub(super) fn search_directories(start: &Path) -> Vec<PathBuf> {
    let resolved = realpath(start);
    let directory = directory_anchor(&resolved).unwrap_or(&resolved);
    let git_root = repository_root(directory);
    let mut directories = Vec::new();
    for candidate in directory.ancestors() {
        directories.push(candidate.to_path_buf());
        if git_root.as_deref() == Some(candidate) {
            break;
        }
    }
    directories
}
