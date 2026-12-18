use std::collections::BTreeSet;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use walkdir::WalkDir;

use crate::project::repository::paths::{basename, contains_word, git_stdout};
use crate::project::repository::tools::Ecosystem;

const TEMPLATE_DIRECTORIES: &str = "template templates";
const VENDORED_DIRECTORIES: &str = "node_modules bower_components vendor third_party .venv venv site-packages .mistral";
const CACHE_DIRECTORIES: &str = "__pycache__";
static CONTAINER_BUILD_FILE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(?:(?:Dockerfile|Containerfile)(?:\..+)?|.+\.[Dd]ockerfile)$").ok());
pub(super) fn path_text(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}
pub(super) fn is_container_build_file(name: &str) -> bool {
    LazyLock::force(&CONTAINER_BUILD_FILE)
        .as_ref()
        .is_some_and(|regex| regex.is_match(name))
}
pub(super) fn manifest_paths(ecosystem: Ecosystem, entries: &BTreeSet<String>, files: &[String]) -> Vec<String> {
    let filename = ecosystem.manifest_filename();
    let mut paths: BTreeSet<String> = files
        .iter()
        .filter(|path| basename(path) == filename)
        .cloned()
        .collect();
    if entries.contains(filename) {
        paths.insert(filename.to_string());
    }
    paths.into_iter().collect()
}
pub fn project_files(root: &Path) -> Vec<String> {
    let mut files = match git_ls_files(root) {
        Some(names) => names,
        None => walked_files(root),
    };
    files.sort();
    files
}
fn git_ls_files(root: &Path) -> Option<Vec<String>> {
    let text = git_stdout(root, &["ls-files", "--cached", "--others", "--exclude-standard", "-z"])?;
    Some(
        text.split('\0')
            .filter(|name| !name.is_empty() && kept_project_file(root, name))
            .map(str::to_string)
            .collect(),
    )
}
fn walked_files(root: &Path) -> Vec<String> {
    let walker = WalkDir::new(root).min_depth(1).into_iter().filter_entry(|entry| {
        let name = entry.file_name().to_string_lossy();
        if name.starts_with('.') || contains_word(TEMPLATE_DIRECTORIES, name.as_ref()) {
            return false;
        }
        !(entry.file_type().is_dir() && ignored_directory(&name))
    });
    walker
        .flatten()
        .filter(|entry| entry.file_type().is_file())
        .filter_map(|entry| entry.path().strip_prefix(root).ok().map(path_text))
        .collect()
}
fn ignored_directory(name: &str) -> bool {
    contains_word(VENDORED_DIRECTORIES, name) || contains_word(CACHE_DIRECTORIES, name)
}
fn kept_project_file(root: &Path, name: &str) -> bool {
    let parts: Vec<&str> = name.split('/').collect();
    if parts.iter().any(|part| contains_word(TEMPLATE_DIRECTORIES, part)) {
        return false;
    }
    if parts.len() > 1 && parts[..parts.len() - 1].iter().any(|part| ignored_directory(part)) {
        return false;
    }
    root.join(name).is_file()
}
