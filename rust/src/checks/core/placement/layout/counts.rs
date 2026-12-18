use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use regex::{Regex, RegexBuilder};

use crate::checks::core::placement::common::{base_name, dir_of, disk_path, finding, normalized};
use crate::imports::paths::splitext;
use crate::reports::findings::{Finding, Severity};

use super::status::{CHECK_ID, HARD_LIMIT_FILES, SCRIPT_SUFFIXES, TARGET_FILES, VAGUE_NAMES, is_code_name};
use super::{CheckedDirectories, Directories, DirectoryFiles};

const VAGUE_MSG: &str = "vague bucket directory '{}/'; name the directory after the responsibility its files share, or move each file beside the code that uses it";
const VAGUE_SPLIT_MSG: &str = "vague split filename '{}'; name modules after a real domain responsibility instead of slicing mechanically into '_part2'/'_helpers'/'_extra' files";

static VAGUE_SPLIT_FILE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    RegexBuilder::new(r"_(?:part|chunk|slice|helpers?|utils?)\d+(?:\.[^.]+)$")
        .case_insensitive(true)
        .build()
        .ok()
});

fn is_empty_module_root(base: &str, path: &str) -> bool {
    if !(path == "__init__.py" || path.ends_with("/__init__.py") || path == "mod.rs" || path.ends_with("/mod.rs")) {
        return false;
    }
    std::fs::read_to_string(disk_path(base, path)).is_ok_and(|text| text.trim().is_empty())
}

fn earlier<'a>(first: &mut Option<&'a str>, path: &'a str) {
    if first.is_none_or(|current| path < current) {
        *first = Some(path);
    }
}

fn counted_files<'a>(base: &str, directory: &str, files: &'a [String]) -> (usize, Option<&'a str>) {
    let routing = matches!(base_name(directory).to_lowercase().as_str(), "pages" | "routes");
    let mut counted = 0usize;
    let mut first: Option<&str> = None;
    for path in files {
        let script_route = routing && SCRIPT_SUFFIXES.contains(&splitext(path).1.to_lowercase().as_str());
        if script_route || is_empty_module_root(base, path) {
            continue;
        }
        counted += 1;
        earlier(&mut first, path);
    }
    (counted, first)
}

pub(super) fn count_finding(base: &str, directory: &str, files: &[String]) -> Option<Finding> {
    let (counted, first) = counted_files(base, directory, files);
    if counted <= TARGET_FILES {
        return None;
    }
    let severity = if counted > HARD_LIMIT_FILES {
        Severity::Error
    } else {
        Severity::Warning
    };
    Some(finding(
        first?,
        1,
        CHECK_ID,
        severity,
        format!(
            "directory holds {counted} code files, over the target of 8 (hard limit 15); move each set of files that share a responsibility into a subdirectory named after it"
        ),
    ))
}

pub(super) fn count_candidates(
    base: &str,
    checked_by_dir: &CheckedDirectories,
    directories: &Directories,
) -> Vec<Finding> {
    let mut checked: Vec<&String> = checked_by_dir.keys().collect();
    checked.sort_unstable();
    checked
        .into_iter()
        .filter_map(|directory| {
            let files = directories.get(directory.as_str())?;
            (files.len() > TARGET_FILES)
                .then(|| count_finding(base, directory, files))
                .flatten()
        })
        .collect()
}

pub(super) fn positioned_candidates(
    candidates: Vec<Finding>,
    checked_by_dir: &CheckedDirectories,
) -> Vec<(Finding, String)> {
    candidates
        .into_iter()
        .filter_map(|candidate| {
            let normalized = normalized(&candidate.path);
            let parent = dir_of(&normalized).to_string();
            checked_by_dir.contains_key(&parent).then_some((candidate, parent))
        })
        .collect()
}

pub(super) fn vague_split_files(checked_paths: &[&str]) -> Vec<Finding> {
    let paths: BTreeSet<&str> = checked_paths.iter().copied().collect();
    paths
        .into_iter()
        .filter(|path| {
            let name = base_name(path);
            is_code_name(name)
                && name.contains('_')
                && VAGUE_SPLIT_FILE.as_ref().is_some_and(|pattern| pattern.is_match(name))
        })
        .map(|path| {
            finding(
                path,
                1,
                CHECK_ID,
                Severity::Warning,
                VAGUE_SPLIT_MSG.replace("{}", base_name(path)),
            )
        })
        .collect()
}

fn component_order(first: &str, second: &str) -> Ordering {
    first.split('/').cmp(second.split('/'))
}

fn bucket_for(directory: &str) -> Option<String> {
    let parts: Vec<&str> = directory.split('/').collect();
    let position = parts
        .iter()
        .position(|part| VAGUE_NAMES.contains(&part.to_lowercase().as_str()))?;
    Some(parts[..=position].join("/"))
}

fn bucket_finding(bucket: String, files: Vec<&str>) -> Option<Finding> {
    let path = files
        .iter()
        .copied()
        .min_by(|first, second| component_order(first, second))?;
    Some(finding(
        path,
        1,
        CHECK_ID,
        Severity::Warning,
        VAGUE_MSG.replace("{}", base_name(&bucket)),
    ))
}

pub(super) fn vague_buckets(directories: &DirectoryFiles<'_>) -> Vec<Finding> {
    let mut buckets: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for &(directory, files) in directories {
        if let Some(bucket) = bucket_for(directory) {
            buckets
                .entry(bucket)
                .or_default()
                .extend(files.iter().map(String::as_str));
        }
    }
    buckets
        .into_iter()
        .filter_map(|(bucket, files)| bucket_finding(bucket, files))
        .collect()
}
