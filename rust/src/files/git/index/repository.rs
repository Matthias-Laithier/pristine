use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::files::git::consts::GIT_ENTRY;

use super::configuration::expand_home;

const GIT_DIRECTORY_ENTRY: &str = "gitdir:";
const COMMON_DIRECTORY_FILE: &str = "commondir";
const HEAD_FILE: &str = "HEAD";
const OBJECTS_DIRECTORY: &str = "objects";
const REFS_DIRECTORY: &str = "refs";
const REFS_PREFIX: &str = "refs/";
const SYMBOLIC_REFERENCE_PREFIX: &str = "ref: ";
const SHA1_HEX_LENGTH: usize = 40;
const SHA256_HEX_LENGTH: usize = 64;
const INFO_DIRECTORY: &str = "info";
const EXCLUDE_FILE: &str = "exclude";

pub const INDEX_FILE: &str = "index";

#[derive(Debug, Clone)]
pub struct Repository {
    worktree: PathBuf,
    git_dir: PathBuf,
    common_dir: PathBuf,
}

impl Repository {
    pub fn discover(directory: &Path) -> Option<Self> {
        let anchor = match fs::metadata(directory) {
            Ok(metadata) if metadata.is_dir() => directory,
            Ok(_) => directory.parent()?,
            Err(_) => return None,
        };
        let mut current: Option<&Path> = Some(anchor);
        while let Some(folder) = current {
            let entry = folder.join(GIT_ENTRY);
            if entry.exists() {
                let git_dir = resolve_git_directory(&entry)?;
                let common_dir = resolve_common_directory(&git_dir);
                return Some(Self {
                    worktree: folder.to_path_buf(),
                    git_dir,
                    common_dir,
                });
            }
            current = folder.parent();
        }
        None
    }

    pub fn worktree(&self) -> &Path {
        &self.worktree
    }

    pub fn git_dir(&self) -> &Path {
        &self.git_dir
    }

    pub fn info_exclude_path(&self) -> PathBuf {
        self.common_dir.join(INFO_DIRECTORY).join(EXCLUDE_FILE)
    }

    pub fn index_paths(&self) -> Option<Vec<String>> {
        let bytes = match fs::read(self.git_dir.join(INDEX_FILE)) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Some(Vec::new()),
            Err(_) => return None,
        };
        super::parse_index(&bytes)
    }
}

fn resolve_git_directory(entry: &Path) -> Option<PathBuf> {
    let git_dir = read_git_directory(entry)?;
    let common = resolve_common_directory(&git_dir);
    let usable =
        has_valid_head(&git_dir) && common.join(OBJECTS_DIRECTORY).is_dir() && common.join(REFS_DIRECTORY).is_dir();
    usable.then_some(git_dir)
}

fn read_git_directory(entry: &Path) -> Option<PathBuf> {
    if entry.is_dir() {
        return Some(entry.to_path_buf());
    }
    let contents = fs::read_to_string(entry).ok()?;
    let target = contents.trim().strip_prefix(GIT_DIRECTORY_ENTRY)?.trim();
    if target.is_empty() {
        return None;
    }
    let path = expand_home(target);
    Some(if path.is_absolute() {
        path
    } else {
        entry.parent()?.join(path)
    })
}

fn resolve_common_directory(git_dir: &Path) -> PathBuf {
    let Ok(contents) = fs::read_to_string(git_dir.join(COMMON_DIRECTORY_FILE)) else {
        return git_dir.to_path_buf();
    };
    let target = contents.trim();
    if target.is_empty() {
        return git_dir.to_path_buf();
    }
    let path = PathBuf::from(target);
    let joined = if path.is_absolute() { path } else { git_dir.join(path) };
    if joined.is_dir() { joined } else { git_dir.to_path_buf() }
}

pub fn is_nested_repository(directory: &Path) -> bool {
    let entry = directory.join(GIT_ENTRY);
    entry.exists() && resolve_git_directory(&entry).is_some()
}

fn has_valid_head(git_dir: &Path) -> bool {
    let Ok(contents) = fs::read_to_string(git_dir.join(HEAD_FILE)) else {
        return false;
    };
    let head = contents.trim_end();
    match head.strip_prefix(SYMBOLIC_REFERENCE_PREFIX) {
        Some(reference) => reference.starts_with(REFS_PREFIX) || reference == HEAD_FILE,
        None => {
            matches!(head.len(), SHA1_HEX_LENGTH | SHA256_HEX_LENGTH)
                && head.bytes().all(|byte| byte.is_ascii_hexdigit())
        }
    }
}

#[cfg(test)]
#[path = "repository_tests.rs"]
mod tests;
