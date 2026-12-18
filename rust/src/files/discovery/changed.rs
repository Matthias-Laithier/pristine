use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use rustc_hash::FxHashSet;

use crate::files::classification::roles::{is_cache, is_vendored};
use crate::files::git;
use crate::files::paths::is_dir;

use super::expand::{discover_files, display_paths};
use super::glob::exclude_matcher;

fn anchor_of(path: &Path) -> PathBuf {
    if is_dir(path) {
        return path.to_path_buf();
    }
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

fn changed_anchor(paths: &[PathBuf]) -> PathBuf {
    paths
        .iter()
        .find(|path| path.exists())
        .map_or_else(|| PathBuf::from("."), |path| anchor_of(path))
}

pub fn discover_changed_files(paths: &[PathBuf], excludes: &[String], base: Option<&str>) -> Option<Vec<String>> {
    let anchor = changed_anchor(paths);
    let changed = git::changed_files(&anchor, base)?;
    let root = git::repository_root(&anchor);
    let kept: Vec<PathBuf> = changed
        .into_iter()
        .filter(|file| {
            let relative = root.as_ref().and_then(|root| file.strip_prefix(root).ok());
            let relative = relative.unwrap_or(file);
            !is_vendored(relative) && !is_cache(relative)
        })
        .collect();
    let matcher = exclude_matcher(excludes);
    let mut shown: FxHashSet<String> = display_paths(&kept)
        .into_iter()
        .filter(|path| !matcher.is_match(path))
        .collect();
    if !paths.is_empty() {
        let discovered: FxHashSet<String> = discover_files(paths, excludes).into_iter().collect();
        shown.retain(|path| discovered.contains(path));
    }
    let mut result: Vec<String> = shown.into_iter().collect();
    result.sort();
    Some(result)
}

pub fn discover_changed_lines(
    paths: &[PathBuf],
    base: Option<&str>,
) -> Option<BTreeMap<String, Option<BTreeSet<u32>>>> {
    let raw = git::changed_line_ranges(&changed_anchor(paths), base)?;
    let files: Vec<PathBuf> = raw.iter().map(|(path, _)| path.clone()).collect();
    Some(
        display_paths(&files)
            .into_iter()
            .zip(raw)
            .map(|(name, (_, lines))| (name, lines.map(BTreeSet::from_iter)))
            .collect(),
    )
}
