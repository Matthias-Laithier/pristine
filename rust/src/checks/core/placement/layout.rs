use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::Path;
use std::rc::Rc;
use std::sync::LazyLock;

use rayon::prelude::*;
use regex::{Regex, RegexBuilder};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::checks::core::placement::common::{base_name, dir_of, disk_path, finding, source_path};
use crate::checks::definitions::{PathCheck, PathCheckContext};
use crate::files::classification::is_generated;
use crate::files::path_roles::{
    PYTEST_CONFTEST, RESULT_CACHE_DIRECTORY, TEST_FILE_NAME, VENDORED_DIRECTORIES, holds_test_material,
};
use crate::files::paths::pure_path_string;
use crate::imports::edges::cwd_realpath;
use crate::imports::paths::{path_suffix, splitext};
use crate::imports::repository::files::{
    UNIGNORED_FILES, expand_repository_files_with_current, is_kept as repository_file_is_kept, ls_files,
};
use crate::imports::repository::graph::{build_import_graph_at, graph_suffixes};
use crate::imports::repository::roots::{GIT_ENTRY, PROJECT_MARKERS};
use crate::imports::repository::session::is_generated as is_generated_source;
use crate::reports::findings::{Finding, Severity};

const CHECK_ID: &str = "STR-9";
const HEADER_BYTES: u64 = 8192;
const TARGET_FILES: usize = 8;
const HARD_LIMIT_FILES: usize = 15;
const SCRIPT_SUFFIXES: &[&str] = &[".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs"];
const CODE_SUFFIXES: &[&str] = &[
    ".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs", ".py", ".pyi",
];
const ROUTING_FOLDERS: &[&str] = &["app", "pages", "routes", "functions", "api"];
const PRESCRIBED_FOLDERS: &[&str] = &["services", "scripts", "bin", "cmd", "static", "public"];
const VAGUE_NAMES: &[&str] = &["common", "misc", "helpers", "utils", "util"];
const PLACED_FOLDERS: &[&str] = &[
    "gen", "codegen", "dist", "build", "out", "esm", "cjs", "alembic", "migrate",
];
const SAMPLE_FOLDERS: &[&str] = &[
    "template",
    "templates",
    "example",
    "examples",
    "stories",
    "storybook",
    "docs",
    "doc",
];
const LONE_MSG: &str = "folder '{}/' holds only this file; move the file into the parent directory, or into the folder of the files it belongs with";
const VAGUE_MSG: &str = "vague bucket directory '{}/'; name the directory after the responsibility its files share, or move each file beside the code that uses it";
const VAGUE_SPLIT_MSG: &str = "vague split filename '{}'; name modules after a real domain responsibility instead of slicing mechanically into '_part2'/'_helpers'/'_extra' files";

static VAGUE_SPLIT_FILE: LazyLock<Regex> = LazyLock::new(|| {
    RegexBuilder::new(r"_(?:part|chunk|slice|helpers?|utils?)\d+(?:\.[^.]+)$")
        .case_insensitive(true)
        .build()
        .expect("vague split filename regex")
});
static WORD_SEPARATORS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[_.\-\s()\[\]]+").expect("word separator regex"));

thread_local! {
    static DIRECTORY_STATUS_CACHE: RefCell<FxHashMap<String, (bool, bool)>> = RefCell::new(FxHashMap::default());
}

type Directories = BTreeMap<String, Vec<String>>;
type Single = (String, String, String, String, String);

struct DirectoryEntry {
    name: String,
    is_dir: bool,
    is_file: bool,
}

#[derive(Default)]
struct DirectoryCache {
    entries: FxHashMap<String, Option<Rc<Vec<DirectoryEntry>>>>,
    mergeable: FxHashMap<String, bool>,
}

fn is_file_at(base: &str, path: &str) -> bool {
    let path = disk_path(base, path);
    let Ok(metadata) = std::fs::symlink_metadata(&path) else {
        return false;
    };
    let file_type = metadata.file_type();
    file_type.is_file() || (file_type.is_symlink() && path.is_file())
}

fn read_directory(base: &str, directory: &str) -> Option<Vec<DirectoryEntry>> {
    std::fs::read_dir(disk_path(base, directory)).ok().map(|entries| {
        entries
            .flatten()
            .map(|entry| {
                let path = entry.path();
                let (is_dir, is_file) = match entry.file_type() {
                    Ok(kind) if kind.is_symlink() => (path.is_dir(), path.is_file()),
                    Ok(kind) => (kind.is_dir(), kind.is_file()),
                    Err(_) => (path.is_dir(), path.is_file()),
                };
                DirectoryEntry {
                    name: entry.file_name().to_string_lossy().into_owned(),
                    is_dir,
                    is_file,
                }
            })
            .collect()
    })
}

impl DirectoryCache {
    fn read(&mut self, base: &str, directory: &str) -> Option<Rc<Vec<DirectoryEntry>>> {
        let key = if directory.is_empty() { "." } else { directory };
        if let Some(entries) = self.entries.get(key) {
            return entries.clone();
        }
        let found = read_directory(base, key).map(Rc::new);
        self.entries.insert(key.to_string(), found.clone());
        found
    }

    fn can_merge(&mut self, base: &str, parent: &str) -> bool {
        if let Some(cached) = self.mergeable.get(parent) {
            return *cached;
        }
        let directory = if parent.is_empty() { "." } else { parent };
        let result = self.read(base, directory).map_or(true, |entries| {
            let mut directories = 0;
            let mut code = 0;
            for entry in entries.iter() {
                if matches!(entry.name.as_str(), "__pycache__" | RESULT_CACHE_DIRECTORY) {
                    continue;
                }
                directories += usize::from(entry.is_dir);
                code += usize::from(entry.is_file && is_code_name(&entry.name));
            }
            directories <= code
        });
        self.mergeable.insert(parent.to_string(), result);
        result
    }
}

pub(crate) fn is_code_name(name: &str) -> bool {
    let Some(dot) = name.rfind('.') else {
        return false;
    };
    if dot == 0 || name.ends_with(".d.ts") || name.contains(".stories.") {
        return false;
    }
    let suffix = if name.starts_with('.') {
        splitext(name).1
    } else {
        &name[dot..]
    };
    CODE_SUFFIXES.contains(&suffix) || CODE_SUFFIXES.contains(&suffix.to_lowercase().as_str())
}

pub(crate) fn is_fast_test_name(name: &str) -> bool {
    name == PYTEST_CONFTEST || ((name.contains("test") || name.contains(".spec.")) && TEST_FILE_NAME.is_match(name))
}

pub(crate) fn directory_status(directory: &str) -> (bool, bool) {
    DIRECTORY_STATUS_CACHE.with(|cache| {
        let cached = cache.borrow().get(directory).copied();
        if let Some(status) = cached {
            return status;
        }
        let status = directory_status_uncached(directory);
        let mut cache = cache.borrow_mut();
        if cache.len() >= 16_384 {
            cache.clear();
        }
        cache.insert(directory.to_string(), status);
        status
    })
}

fn directory_status_uncached(directory: &str) -> (bool, bool) {
    if directory.is_empty() || directory == "." {
        return (true, true);
    }
    let weird = directory.contains("//") || directory.contains("/./");
    let normalized = if weird {
        pure_path_string(directory)
    } else {
        directory.to_string()
    };
    let raw: Vec<&str> = normalized.split('/').collect();
    let parts: Vec<&str> = if raw.first().is_some_and(|part| part.is_empty()) {
        std::iter::once("/")
            .chain(raw.into_iter().filter(|part| !part.is_empty()))
            .collect()
    } else {
        raw
    };
    let mut sample = true;
    for part in parts {
        if VENDORED_DIRECTORIES.contains(part) || holds_test_material(part) {
            return (false, false);
        }
        let low = part.to_lowercase();
        if low.starts_with('.')
            || low.ends_with("generated")
            || low.contains("migration")
            || PLACED_FOLDERS.contains(&low.as_str())
        {
            return (false, false);
        }
        sample &= !SAMPLE_FOLDERS.contains(&low.as_str());
    }
    (true, sample)
}

fn is_empty_init(base: &str, path: &str) -> bool {
    if path != "__init__.py" && !path.ends_with("/__init__.py") {
        return false;
    }
    std::fs::read_to_string(disk_path(base, path)).is_ok_and(|text| text.trim().is_empty())
}

fn is_generated_file(base: &str, path: &str) -> bool {
    let Ok(file) = std::fs::File::open(disk_path(base, path)) else {
        return false;
    };
    let mut bytes = Vec::new();
    if file.take(HEADER_BYTES).read_to_end(&mut bytes).is_err() {
        return false;
    }
    is_generated(&String::from_utf8_lossy(&bytes))
}

fn count_finding(base: &str, directory: &str, files: &[String]) -> Option<Finding> {
    let routing = matches!(base_name(directory).to_lowercase().as_str(), "pages" | "routes");
    let counted: Vec<String> = files
        .iter()
        .filter(|path| {
            let script_route = routing && SCRIPT_SUFFIXES.contains(&splitext(path).1.to_lowercase().as_str());
            !script_route && !is_empty_init(base, path)
        })
        .cloned()
        .collect();
    if counted.len() <= TARGET_FILES {
        return None;
    }
    let severity = if counted.len() > HARD_LIMIT_FILES {
        Severity::Error
    } else {
        Severity::Warning
    };
    let path = counted.iter().min()?;
    Some(finding(
        path,
        1,
        CHECK_ID,
        severity,
        format!(
            "directory holds {} code files, over the target of 8 (hard limit 15); move each set of files that share a responsibility into a subdirectory named after it",
            counted.len()
        ),
    ))
}

fn words(text: &str) -> Vec<String> {
    let mut output = Vec::new();
    let mut current = String::new();
    let mut previous: Option<char> = None;
    for character in text.chars() {
        let mut buffer = [0; 4];
        let separator = WORD_SEPARATORS.is_match(character.encode_utf8(&mut buffer));
        let camel = previous.is_some_and(|prior| prior.is_ascii_lowercase() || prior.is_ascii_digit())
            && character.is_ascii_uppercase();
        if separator || camel {
            if !current.is_empty() {
                output.push(std::mem::take(&mut current).to_lowercase());
            }
        } else {
            current.push(character);
        }
        previous = Some(character);
    }
    if !current.is_empty() {
        output.push(current.to_lowercase());
    }
    output
}

fn is_lone(base: &str, directory: &str, parent: &str, folder: &str, name: &str, cache: &mut DirectoryCache) -> bool {
    let folder_words = words(folder);
    let name_words = words(name);
    let folders: FxHashSet<String> = directory.to_lowercase().split('/').map(str::to_string).collect();
    let dot = name.rfind('.');
    let (stem, extension) = match dot {
        Some(index) if index > 0 && !name.starts_with('.') => (&name[..index], &name[index..]),
        _ => splitext(name),
    };
    if matches!(name, "__init__.py" | "__main__.py")
        || stem == "index"
        || name_words.get(..folder_words.len()) == Some(folder_words.as_slice())
        || folder_words.iter().any(|word| word == "test")
    {
        return false;
    }
    if folders
        .iter()
        .any(|folder| PRESCRIBED_FOLDERS.contains(&folder.as_str()))
        || (SCRIPT_SUFFIXES.contains(&extension)
            && folders.iter().any(|folder| ROUTING_FOLDERS.contains(&folder.as_str())))
    {
        return false;
    }
    let Some(entries) = cache.read(base, directory) else {
        return false;
    };
    let names: Vec<String> = entries
        .iter()
        .map(|entry| entry.name.clone())
        .filter(|name| !matches!(name.as_str(), "__pycache__" | RESULT_CACHE_DIRECTORY))
        .collect();
    names.len() == 1 && names[0] == name && cache.can_merge(base, parent)
}

fn single_file_folders(
    base: &str,
    directories: &Directories,
    checked_by_dir: &Directories,
    cache: &mut DirectoryCache,
) -> Vec<Finding> {
    let mut layouts = FxHashSet::default();
    let mut singles: Vec<Single> = Vec::new();
    for (directory, files) in directories {
        let folder = base_name(directory).to_string();
        if files.len() > 1 {
            layouts.insert(folder.to_lowercase());
        } else if !folder.is_empty() && checked_by_dir.contains_key(directory) {
            singles.push((
                directory.clone(),
                dir_of(directory).to_string(),
                folder,
                base_name(&files[0]).to_string(),
                files[0].clone(),
            ));
        }
    }
    singles.retain(|single| !layouts.contains(&single.2.to_lowercase()));
    if singles.is_empty() {
        return Vec::new();
    }
    let needed: FxHashSet<String> = singles.iter().map(|single| single.1.clone()).collect();
    let mut slots: BTreeMap<(String, String), usize> = singles
        .iter()
        .map(|single| ((single.1.clone(), single.3.clone()), 0))
        .collect();
    for (directory, files) in directories {
        let parent = dir_of(directory);
        if !needed.contains(parent) {
            continue;
        }
        for file in files {
            let key = (parent.to_string(), base_name(file).to_string());
            if let Some(slot) = slots.get_mut(&key) {
                *slot += 1;
            }
        }
    }
    singles
        .into_iter()
        .filter(|(directory, parent, folder, name, _)| {
            slots.get(&(parent.clone(), name.clone())).copied().unwrap_or(0) <= 1
                && is_lone(base, directory, parent, folder, name, &mut *cache)
        })
        .map(|(_, _, folder, _, path)| finding(&path, 1, CHECK_ID, Severity::Warning, LONE_MSG.replace("{}", &folder)))
        .collect()
}

fn vague_split_files(checked_paths: &[String]) -> Vec<Finding> {
    let paths: BTreeSet<String> = checked_paths.iter().cloned().collect();
    paths
        .into_iter()
        .filter(|path| {
            let name = base_name(path);
            is_code_name(name) && VAGUE_SPLIT_FILE.is_match(name)
        })
        .map(|path| {
            let name = base_name(&path);
            finding(
                &path,
                1,
                CHECK_ID,
                Severity::Warning,
                VAGUE_SPLIT_MSG.replace("{}", name),
            )
        })
        .collect()
}

fn component_order(first: &str, second: &str) -> Ordering {
    first.split('/').cmp(second.split('/'))
}

fn vague_buckets(directories: &Directories) -> Vec<Finding> {
    let mut buckets: Directories = BTreeMap::new();
    for (directory, files) in directories {
        let parts: Vec<&str> = directory.split('/').collect();
        if let Some(position) = parts
            .iter()
            .position(|part| VAGUE_NAMES.contains(&part.to_lowercase().as_str()))
        {
            let bucket = parts[..=position].join("/");
            buckets.entry(bucket).or_default().extend(files.iter().cloned());
        }
    }
    buckets
        .into_iter()
        .map(|(bucket, files)| {
            let path = files
                .iter()
                .min_by(|first, second| component_order(first, second))
                .expect("nonempty bucket");
            finding(
                path,
                1,
                CHECK_ID,
                Severity::Warning,
                VAGUE_MSG.replace("{}", base_name(&bucket)),
            )
        })
        .collect()
}

fn layout_suffixes() -> Vec<String> {
    graph_suffixes()
        .into_iter()
        .map(str::to_string)
        .chain(std::iter::once(".pyi".to_string()))
        .chain(CODE_SUFFIXES.iter().map(|suffix| suffix.to_uppercase()))
        .collect()
}

fn has_layout_suffix(path: &str, suffixes: &[String]) -> bool {
    suffixes.iter().any(|suffix| path_suffix(path) == suffix.as_str())
}

fn fast_repository_files(
    paths: &[String],
    base: &str,
    suffixes: &[String],
    cache: &mut DirectoryCache,
) -> Option<Vec<String>> {
    if paths
        .iter()
        .any(|path| path.starts_with('/') || path.split('/').any(|part| part == ".."))
    {
        return None;
    }
    let root = Path::new(base);
    if std::fs::canonicalize(root).ok()?.as_path() != root
        || !root.join(GIT_ENTRY).exists()
        || !PROJECT_MARKERS.iter().any(|marker| root.join(marker).is_file())
    {
        return None;
    }
    let explicit: FxHashSet<&str> = paths.iter().map(String::as_str).collect();
    let mut listed: Directories = BTreeMap::new();
    for name in ls_files(root, UNIGNORED_FILES)? {
        if explicit.contains(name.as_str()) || !has_layout_suffix(&name, suffixes) || !repository_file_is_kept(&name) {
            continue;
        }
        listed.entry(dir_of(&name).to_string()).or_default().push(name);
    }
    let directories: Vec<&String> = listed.keys().collect();
    let loaded: Vec<(String, Option<Vec<DirectoryEntry>>)> = directories
        .par_iter()
        .map(|directory| {
            let key = if directory.is_empty() { "." } else { directory.as_str() };
            (key.to_string(), read_directory(base, key))
        })
        .collect();
    for (key, entries) in loaded {
        cache.entries.insert(key, entries.map(Rc::new));
    }

    let mut files: Vec<String> = paths
        .iter()
        .filter(|path| has_layout_suffix(path, suffixes))
        .cloned()
        .collect();
    for (directory, names) in listed {
        if let Some(entries) = cache.read(base, &directory) {
            let existing: FxHashSet<&str> = entries
                .iter()
                .filter(|entry| entry.is_file)
                .map(|entry| entry.name.as_str())
                .collect();
            files.extend(names.into_iter().filter(|name| existing.contains(base_name(name))));
        } else {
            files.extend(names.into_iter().filter(|name| is_file_at(base, name)));
        }
    }
    files.sort_unstable();
    files.dedup();
    Some(files)
}

fn has_generated(base: &str, files: &[String], sources: Option<&FxHashSet<String>>) -> bool {
    let graph_suffixes = sources.is_none().then(graph_suffixes);
    files
        .iter()
        .filter(|path| sources.is_none_or(|sources| !sources.contains(*path)))
        .any(|path| {
            if !is_generated_file(base, path) {
                return false;
            }
            let Some(suffixes) = &graph_suffixes else {
                return true;
            };
            if !suffixes.contains(&path_suffix(path)) {
                return true;
            }
            std::fs::read(disk_path(base, path))
                .map_or(true, |bytes| is_generated_source(&String::from_utf8_lossy(&bytes)))
        })
}

fn finish_directory_grouping(
    paths: &[String],
    base: &str,
    checked_by_dir: &Directories,
    all_files: Vec<String>,
    sources: Option<FxHashSet<String>>,
    cache: &mut DirectoryCache,
) -> Vec<Finding> {
    let all_files: BTreeSet<String> = all_files.into_iter().collect();
    let mut directories: Directories = BTreeMap::new();
    for raw in all_files {
        let normalized = source_path(&raw);
        let name = base_name(&normalized);
        let directory = dir_of(&normalized);
        if is_code_name(name) && !is_fast_test_name(name) && directory_status(directory).0 {
            directories.entry(directory.to_string()).or_default().push(normalized);
        }
    }
    let grouped: Directories = directories
        .iter()
        .filter(|(directory, _)| directory_status(directory).1)
        .map(|(directory, files)| (directory.clone(), files.clone()))
        .collect();
    let mut candidates = Vec::new();
    for directory in checked_by_dir.keys() {
        if directories
            .get(directory)
            .is_some_and(|files| files.len() > TARGET_FILES)
            && let Some(finding) = directories
                .get(directory)
                .and_then(|files| count_finding(base, directory, files))
        {
            candidates.push(finding);
        }
    }
    candidates.extend(single_file_folders(base, &grouped, checked_by_dir, cache));
    candidates.extend(vague_buckets(&grouped));
    let eligible: Vec<String> = paths
        .iter()
        .filter(|path| !is_fast_test_name(base_name(path)) && directory_status(dir_of(&source_path(path))).1)
        .cloned()
        .collect();
    candidates.extend(vague_split_files(&eligible));

    let mut generated: FxHashMap<String, bool> = FxHashMap::default();
    let mut kept = Vec::new();
    for mut candidate in candidates {
        let parent = dir_of(&source_path(&candidate.path)).to_string();
        if !checked_by_dir.contains_key(&parent) {
            continue;
        }
        let is_generated = *generated.entry(parent.clone()).or_insert_with(|| {
            directories
                .get(&parent)
                .is_some_and(|files| has_generated(base, files, sources.as_ref()))
        });
        if is_generated {
            continue;
        }
        let checked = &checked_by_dir[&parent];
        if checked.is_empty() {
            continue;
        }
        if !checked.contains(&candidate.path) {
            candidate.path = checked.iter().min().expect("nonempty checked files").clone();
        }
        kept.push(candidate);
    }
    kept
}

pub(crate) fn check_directory_grouping_at(paths: &[String], base: &str) -> Vec<Finding> {
    let mut checked_by_dir: Directories = BTreeMap::new();
    for path in paths {
        checked_by_dir
            .entry(dir_of(&source_path(path)).to_string())
            .or_default()
            .push(path.clone());
    }
    let mut cache = DirectoryCache::default();
    let suffixes = layout_suffixes();
    if let Some(all_files) = fast_repository_files(paths, base, &suffixes, &mut cache) {
        return finish_directory_grouping(paths, base, &checked_by_dir, all_files, None, &mut cache);
    }

    let suffix_refs: Vec<&str> = suffixes.iter().map(String::as_str).collect();
    let (all_files, _) = expand_repository_files_with_current(paths, false, Some(&suffix_refs), base);
    let graph = build_import_graph_at(paths, base, None);
    let sources: FxHashSet<String> = graph.sources.keys().cloned().collect();
    finish_directory_grouping(paths, base, &checked_by_dir, all_files, Some(sources), &mut cache)
}

pub(crate) fn check_directory_grouping(ctx: &PathCheckContext) -> Vec<Finding> {
    check_directory_grouping_at(ctx.files, &cwd_realpath())
}

pub(crate) const CHECK: PathCheck = PathCheck {
    check_id: CHECK_ID,
    title: "Directory Layout",
    summary: "Directories holding more than 8 code files directly (error above 15), folders holding a single code file, and vague bucket directories (common/, misc/, helpers/, utils/, util/). Empty __init__.py files, file-based routes, migrations, generated, vendored, and test paths are exempt.",
    run: check_directory_grouping,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::core::placement::common::is_test_directory;
    use crate::checks::core::placement::common::test_support::TempRepo;

    #[test]
    fn enforces_file_count_thresholds_and_routing_exemption() {
        let repo = TempRepo::new("counts");
        let paths: Vec<String> = (0..16).map(|index| format!("billing/src/ledger_{index}.py")).collect();
        for path in &paths {
            repo.write(path, "VALUE = 1\n");
        }
        let findings = check_directory_grouping_at(&paths, repo.root());
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].severity, Severity::Error);
        assert!(findings[0].message.contains("16 code files"));

        let routes: Vec<String> = (0..20)
            .map(|index| format!("web/src/pages/route_{index}.tsx"))
            .collect();
        for path in &routes {
            repo.write(path, "export const route = 1;\n");
        }
        assert!(check_directory_grouping_at(&routes, repo.root()).is_empty());
    }

    #[test]
    fn reports_vague_buckets_once_and_ignores_exempt_folders() {
        let repo = TempRepo::new("buckets");
        let paths = vec![
            "billing/src/common/dates.py".to_string(),
            "billing/src/common/money.py".to_string(),
        ];
        for path in &paths {
            repo.write(path, "VALUE = 1\n");
        }
        let findings = check_directory_grouping_at(&paths, repo.root());
        assert_eq!(findings.len(), 1);
        assert!(findings[0].message.contains("vague bucket directory 'common/'"));

        let exempt = vec![
            "billing/tests/helpers/dates.py".to_string(),
            "billing/tests/helpers/money.py".to_string(),
        ];
        for path in &exempt {
            repo.write(path, "VALUE = 1\n");
        }
        assert!(check_directory_grouping_at(&exempt, repo.root()).is_empty());
    }

    #[test]
    fn reports_only_a_mergeable_single_file_folder() {
        let repo = TempRepo::new("single");
        let paths = vec![
            "billing/src/ledger.py".to_string(),
            "billing/src/pricing.py".to_string(),
            "billing/src/refunds/refund_policy.py".to_string(),
        ];
        for path in &paths {
            repo.write(path, "VALUE = 1\n");
        }
        let findings = check_directory_grouping_at(&paths, repo.root());
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].path, "billing/src/refunds/refund_policy.py");

        repo.write("billing/src/refunds/README.md", "# Refunds\n");
        assert!(check_directory_grouping_at(&paths, repo.root()).is_empty());
    }

    #[test]
    fn suppresses_generated_directories_and_empty_init_files() {
        let repo = TempRepo::new("generated");
        let mut paths: Vec<String> = (0..8).map(|index| format!("sdk/models/ledger_{index}.py")).collect();
        paths.push("sdk/models/__init__.py".to_string());
        for path in &paths {
            repo.write(path, "");
        }
        assert!(check_directory_grouping_at(&paths, repo.root()).is_empty());
        repo.write("sdk/models/model.py", "# Code generated by Speakeasy. DO NOT EDIT.\n");
        paths.push("sdk/models/model.py".to_string());
        for index in 0..8 {
            repo.write(&format!("sdk/models/ledger_{index}.py"), "VALUE = 1\n");
        }
        assert!(check_directory_grouping_at(&paths, repo.root()).is_empty());
    }

    #[test]
    fn directory_status_covers_samples_and_test_material() {
        assert_eq!(directory_status("billing/src"), (true, true));
        assert_eq!(directory_status("billing/src/templates"), (true, false));
        assert_eq!(directory_status("billing/tests/helpers"), (false, false));
        assert!(is_test_directory("billing/tests"));
    }

    #[test]
    fn count_thresholds_match_target_and_hard_limit() {
        let repo = TempRepo::new("thresholds");
        for (count, expected) in [
            (8, None),
            (9, Some(Severity::Warning)),
            (15, Some(Severity::Warning)),
            (16, Some(Severity::Error)),
        ] {
            let paths: Vec<String> = (0..count)
                .map(|index| format!("billing/case{count}/ledger_{index}.py"))
                .collect();
            for path in &paths {
                repo.write(path, "VALUE = 1\n");
            }
            let findings = check_directory_grouping_at(&paths, repo.root());
            match expected {
                None => assert!(findings.is_empty(), "count {count}"),
                Some(severity) => {
                    assert_eq!(findings.len(), 1, "count {count}");
                    assert_eq!(findings[0].severity, severity, "count {count}");
                }
            }
        }
    }

    #[test]
    fn conventional_lone_files_are_exempt() {
        for lone in [
            "billing/src/refunds/__init__.py",
            "web/src/refunds/index.ts",
            "web/src/app/refunds/page.tsx",
            "web/src/app/api/refunds/route.ts",
            "billing/migrations/versions/0001_refunds.py",
            "billing/tests/refunds/test_refund_policy.py",
            "billing/src/services/refunds/stripe.py",
            "billing/src/templates/refunds/refund_policy.py",
            "billing/src/refunds/refunds.py",
        ] {
            let repo = TempRepo::new("conventional");
            let paths = vec![
                "billing/src/ledger.py".to_string(),
                "billing/src/pricing.py".to_string(),
                lone.to_string(),
            ];
            for path in &paths {
                repo.write(path, "VALUE = 1\n");
            }
            assert!(check_directory_grouping_at(&paths, repo.root()).is_empty(), "{lone}");
        }
    }

    #[test]
    fn vague_split_filenames_are_reported() {
        let repo = TempRepo::new("split-names");
        let paths = vec![
            "billing/src/refunds/policy_part2.py".to_string(),
            "billing/src/refunds/policy.py".to_string(),
        ];
        for path in &paths {
            repo.write(path, "VALUE = 1\n");
        }
        let findings = check_directory_grouping_at(&paths, repo.root());
        assert_eq!(findings.len(), 1);
        assert!(findings[0].message.contains("vague split filename 'policy_part2.py'"));
    }

    #[test]
    fn fast_listing_matches_repository_expansion() {
        let repo = TempRepo::new("fast-listing");
        repo.write("Cargo.toml", "");
        repo.write(".gitignore", "pkg/ignored.py\n");
        repo.write("pkg/checked.py", "VALUE = 1\n");
        repo.write("pkg/other.py", "VALUE = 2\n");
        repo.write("pkg/ignored.py", "VALUE = 3\n");
        repo.write("pkg/deleted.py", "VALUE = 4\n");
        repo.write("gone/deleted.py", "VALUE = 5\n");
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(repo.root())
            .args(["add", "--", "pkg/deleted.py", "gone/deleted.py"])
            .status()
            .expect("git add");
        assert!(status.success());
        std::fs::remove_file(Path::new(repo.root()).join("pkg/deleted.py")).expect("delete tracked fixture");
        std::fs::remove_dir_all(Path::new(repo.root()).join("gone")).expect("delete tracked directory");

        let paths = vec!["pkg/checked.py".to_string()];
        let suffixes = layout_suffixes();
        let mut cache = DirectoryCache::default();
        let fast = fast_repository_files(&paths, repo.root(), &suffixes, &mut cache).expect("fast listing");
        let suffix_refs: Vec<&str> = suffixes.iter().map(String::as_str).collect();
        let (expanded, _) = expand_repository_files_with_current(&paths, false, Some(&suffix_refs), repo.root());
        assert_eq!(fast, expanded);
        assert!(fast.contains(&"pkg/other.py".to_string()));
        assert!(!fast.contains(&"pkg/ignored.py".to_string()));
        assert!(!fast.contains(&"pkg/deleted.py".to_string()));
        assert!(!fast.contains(&"gone/deleted.py".to_string()));
    }

    #[test]
    fn fast_listing_still_suppresses_generated_directories() {
        let repo = TempRepo::new("fast-generated");
        repo.write("Cargo.toml", "");
        let mut paths: Vec<String> = (0..9).map(|index| format!("pkg/model_{index}.py")).collect();
        for path in &paths {
            repo.write(path, "VALUE = 1\n");
        }
        paths.push("pkg/generated.py".to_string());
        repo.write("pkg/generated.py", "# Code generated by tool. DO NOT EDIT.\n");
        assert!(check_directory_grouping_at(&paths, repo.root()).is_empty());
    }
}
