mod cache;
mod counts;
mod fast_root;
mod repository;
#[cfg(test)]
mod repository_tests;
mod singles;
mod status;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use rayon::prelude::*;
use rustc_hash::FxHashMap;

use crate::checks::core::placement::common::{base_name, dir_of, is_fast_test_name, normalized};
use crate::checks::core::placement::directory_status::directory_status;
use crate::checks::definitions::{FindingScope, PathCheck, PathCheckContext};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::imports::edges::cwd_realpath;
use crate::imports::repository::files::expand_repository_files_with_current;
use crate::reports::findings::Finding;
use crate::reports::outcomes::Outcome;

use cache::DirectoryCache;
use counts::{count_candidates, positioned_candidates, vague_buckets, vague_split_files};
use repository::{fast_repository_files, has_generated, layout_suffix_set, layout_suffixes};
use singles::single_file_folders;
use status::{CHECK_ID, is_code_name};

type Directories = BTreeMap<String, Vec<String>>;
type CheckedDirectories = FxHashMap<String, (Vec<usize>, bool)>;
type DirectoryFiles<'a> = Vec<(&'a str, &'a [String])>;

pub const CHECK: PathCheck = PathCheck {
    languages: crate::checks::definitions::SOURCE_LANGUAGES,
    check_id: CHECK_ID,
    anchor: FindingScope::File,
    facts: &[],
    title: "Directory Layout",
    summary: concat!(
        "Directories holding more than 8 code files directly (error above 15), folders holding a single code file, ",
        "and vague bucket directories (common/, misc/, helpers/, utils/, util/). Empty __init__.py files, file-based ",
        "routes, migrations, generated, vendored, and test paths are exempt."
    ),
    run: check_directory_grouping,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::path(
    "src/utils/helper.rs",
    &[
        ("src/lib.rs", "pub mod utils;\n"),
        ("src/utils/mod.rs", "pub mod helper;\n"),
        ("src/utils/helper.rs", "pub fn scrub(v: u64) -> u64 { v }\n"),
    ],
));

fn checked_directories(paths: &[String]) -> (CheckedDirectories, Vec<usize>) {
    let mut checked = CheckedDirectories::default();
    let mut eligible = Vec::new();
    for (index, path) in paths.iter().enumerate() {
        let normalized = normalized(path);
        let directory = dir_of(&normalized);
        let sample = if let Some((files, sample)) = checked.get_mut(directory) {
            files.push(index);
            *sample
        } else {
            let sample = directory_status(directory).1;
            checked.insert(directory.to_string(), (vec![index], sample));
            sample
        };
        if sample && !is_fast_test_name(base_name(path)) && is_code_name(base_name(path)) {
            eligible.push(index);
        }
    }
    (checked, eligible)
}

fn directory_files(all_files: &[String]) -> Directories {
    let mut directories = Directories::new();
    for raw in all_files {
        let normalized = normalized(raw);
        let name = base_name(&normalized);
        if !is_code_name(name) || is_fast_test_name(name) {
            continue;
        }
        let directory = dir_of(&normalized);
        if let Some(files) = directories.get_mut(directory) {
            files.push(normalized.into_owned());
        } else if directory_status(directory).0 {
            directories.insert(directory.to_string(), vec![normalized.into_owned()]);
        }
    }
    for files in directories.values_mut() {
        files.sort_unstable();
        files.dedup();
    }
    directories
}

fn sampled_directories(directories: &Directories) -> DirectoryFiles<'_> {
    directories
        .iter()
        .filter(|(directory, _)| directory_status(directory).1)
        .map(|(directory, files)| (directory.as_str(), files.as_slice()))
        .collect()
}

fn generated_parents(
    base: &str,
    positioned: &[(Finding, String)],
    directories: &Directories,
    outcomes: Option<&FxHashMap<String, Outcome>>,
) -> FxHashMap<String, bool> {
    let mut parents: Vec<String> = positioned.iter().map(|(_, parent)| parent.clone()).collect();
    parents.sort_unstable();
    parents.dedup();
    parents
        .into_par_iter()
        .map(|parent| {
            let is_generated = directories
                .get(&parent)
                .is_some_and(|files| has_generated(base, files, outcomes));
            (parent, is_generated)
        })
        .collect()
}

fn keep_finding(
    mut candidate: Finding,
    parent: String,
    checked_by_dir: &CheckedDirectories,
    paths: &[String],
    generated: &FxHashMap<String, bool>,
) -> Option<Finding> {
    if generated[parent.as_str()] {
        return None;
    }
    let (checked, _) = &checked_by_dir[&parent];
    let replacement = checked.iter().map(|&index| paths[index].as_str()).min()?;
    if !checked.iter().any(|&index| paths[index] == candidate.path) {
        candidate.path = replacement.to_string();
    }
    Some(candidate)
}

fn run_directory_grouping(paths: &[String], base: &str, outcomes: Option<&FxHashMap<String, Outcome>>) -> Vec<Finding> {
    let (checked_by_dir, eligible) = checked_directories(paths);
    let mut cache = DirectoryCache::default();
    let suffix_set = layout_suffix_set();
    let all_files = if let Some(files) = fast_repository_files(paths, base, suffix_set, &mut cache) {
        files
    } else {
        let suffixes = layout_suffixes();
        let suffix_refs: Vec<&str> = suffixes.iter().map(String::as_str).collect();
        let (files, _) = expand_repository_files_with_current(paths, false, Some(&suffix_refs), base);
        files
    };
    let directories = directory_files(&all_files);
    let sampled = sampled_directories(&directories);
    let mut candidates = count_candidates(base, &checked_by_dir, &directories);
    candidates.extend(single_file_folders(base, &sampled, &checked_by_dir, &mut cache));
    candidates.extend(vague_buckets(&sampled));
    let eligible: Vec<&str> = eligible.iter().map(|&index| paths[index].as_str()).collect();
    candidates.extend(vague_split_files(&eligible));
    let positioned = positioned_candidates(candidates, &checked_by_dir);
    let generated = generated_parents(base, &positioned, &directories, outcomes);
    positioned
        .into_iter()
        .filter_map(|(candidate, parent)| keep_finding(candidate, parent, &checked_by_dir, paths, &generated))
        .collect()
}

#[cfg(test)]
pub(crate) fn check_directory_grouping_at(paths: &[String], base: &str) -> Vec<Finding> {
    run_directory_grouping(paths, base, None)
}

pub(crate) fn check_directory_grouping(ctx: &PathCheckContext) -> Vec<Finding> {
    run_directory_grouping(ctx.files, &cwd_realpath(), Some(ctx.outcomes))
}
