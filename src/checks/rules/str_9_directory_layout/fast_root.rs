use std::path::{Path, PathBuf};

use crate::imports::repository::roots::{GIT_ENTRY, PROJECT_MARKERS};

pub(super) struct FastRoot {
    pub(super) root: PathBuf,
    pub(super) prefix: Option<String>,
}

fn has_parent_segment(path: &str) -> bool {
    path.split('/').any(|part| part == "..")
}

fn is_valid_git_root(root: &Path) -> bool {
    std::fs::canonicalize(root).ok().as_deref() == Some(root)
        && root.join(GIT_ENTRY).exists()
        && PROJECT_MARKERS.iter().any(|marker| root.join(marker).is_file())
}

fn all_under_root(paths: &[String], root: &str) -> bool {
    paths
        .iter()
        .all(|p| p.strip_prefix(root).is_some_and(|rest| rest.starts_with('/')))
}

fn absolute_fast_root(paths: &[String]) -> Option<FastRoot> {
    if paths.iter().any(|p| !p.starts_with('/') || has_parent_segment(p)) {
        return None;
    }
    let git_root = Path::new(paths.first()?)
        .parent()?
        .ancestors()
        .find(|d| d.join(GIT_ENTRY).exists())?;
    let root_str = git_root.to_str()?.trim_end_matches('/');
    if root_str.is_empty() || !is_valid_git_root(git_root) || !all_under_root(paths, root_str) {
        return None;
    }
    Some(FastRoot {
        root: git_root.to_path_buf(),
        prefix: Some(root_str.to_string()),
    })
}

pub(super) fn fast_root(base: &str, paths: &[String]) -> Option<FastRoot> {
    if paths.is_empty() {
        return None;
    }
    if paths.iter().all(|p| !p.starts_with('/') && !has_parent_segment(p)) {
        let root = Path::new(base);
        return is_valid_git_root(root).then(|| FastRoot {
            root: root.to_path_buf(),
            prefix: None,
        });
    }
    absolute_fast_root(paths)
}
