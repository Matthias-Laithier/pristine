use std::io::Read;
use std::sync::LazyLock;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::checks::core::placement::common::{base_name, dir_of, disk_path};
use crate::files::classification::is_generated;
use crate::imports::paths::path_suffix;
use crate::imports::repository::files::{UNIGNORED_FILES, is_kept as repository_file_is_kept, ls_files};
use crate::imports::repository::graph::graph_suffixes;
use crate::reports::outcomes::Outcome;

use super::cache::{DirectoryCache, is_file_at};
use super::fast_root::fast_root;
use super::status::CODE_SUFFIXES;

const HEADER_BYTES: u64 = 8192;

static LAYOUT_SUFFIXES: LazyLock<Vec<String>> = LazyLock::new(|| {
    let mut suffixes: Vec<String> = graph_suffixes().into_iter().map(str::to_string).collect();
    suffixes.extend(CODE_SUFFIXES.iter().map(|suffix| (*suffix).to_string()));
    suffixes.extend(CODE_SUFFIXES.iter().map(|suffix| suffix.to_uppercase()));
    suffixes.sort_unstable();
    suffixes.dedup();
    suffixes
});

static LAYOUT_SUFFIX_SET: LazyLock<FxHashSet<&'static str>> =
    LazyLock::new(|| LAYOUT_SUFFIXES.iter().map(String::as_str).collect());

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

pub(super) fn layout_suffixes() -> &'static [String] {
    LAYOUT_SUFFIXES.as_slice()
}

pub(super) fn layout_suffix_set() -> &'static FxHashSet<&'static str> {
    &LAYOUT_SUFFIX_SET
}

fn listed_directories<'a>(
    listed_names: &'a [String],
    explicit: &FxHashSet<&str>,
    suffixes: &FxHashSet<&str>,
) -> FxHashMap<&'a str, Vec<&'a str>> {
    let mut kept_dirs: FxHashMap<&'a str, bool> = FxHashMap::default();
    let mut listed: FxHashMap<&'a str, Vec<&'a str>> = FxHashMap::default();
    for name in listed_names {
        let name = name.as_str();
        if explicit.contains(name) || !suffixes.contains(path_suffix(name)) {
            continue;
        }
        let directory = dir_of(name);
        let kept = *kept_dirs
            .entry(directory)
            .or_insert_with(|| repository_file_is_kept(name));
        if kept {
            listed.entry(directory).or_default().push(name);
        }
    }
    listed
}

fn prefixed(prefix: Option<&str>, relative: &str) -> String {
    match prefix {
        Some(root) if relative.is_empty() => root.to_string(),
        Some(root) => format!("{root}/{relative}"),
        None => relative.to_string(),
    }
}

fn extend_existing_names(
    base: &str,
    prefix: Option<&str>,
    names: &[&str],
    existing: Option<&FxHashSet<&str>>,
    files: &mut Vec<String>,
) {
    let keep = |name: &&str| match existing {
        Some(set) => set.contains(base_name(name)),
        None => is_file_at(base, name),
    };
    files.extend(names.iter().copied().filter(keep).map(|name| prefixed(prefix, name)));
}

fn extend_listed_directory(
    base: &str,
    prefix: Option<&str>,
    directory: &str,
    names: &[&str],
    cache: &mut DirectoryCache,
    files: &mut Vec<String>,
) {
    let cache_dir = prefixed(prefix, directory);
    let entries = cache.read(base, &cache_dir);
    let existing = entries.as_deref().map(|list| {
        list.iter()
            .filter(|e| e.is_file)
            .map(|e| e.name.as_str())
            .collect::<FxHashSet<&str>>()
    });
    extend_existing_names(base, prefix, names, existing.as_ref(), files);
}

fn explicit_relative_paths<'a>(paths: &'a [String], prefix: Option<&str>) -> FxHashSet<&'a str> {
    paths
        .iter()
        .filter_map(|p| prefix.map_or(Some(p.as_str()), |root| p.strip_prefix(root)?.strip_prefix('/')))
        .collect()
}

fn preload_listed_directories(
    cache: &mut DirectoryCache,
    lookup_base: &str,
    prefix: Option<&str>,
    listed: &FxHashMap<&str, Vec<&str>>,
) {
    if prefix.is_some() {
        let keys: Vec<String> = listed.keys().map(|dir| prefixed(prefix, dir)).collect();
        cache.preload(lookup_base, keys.iter().map(String::as_str));
    } else {
        cache.preload(lookup_base, listed.keys().copied());
    }
}

pub(super) fn fast_repository_files(
    paths: &[String],
    base: &str,
    suffixes: &FxHashSet<&str>,
    cache: &mut DirectoryCache,
) -> Option<Vec<String>> {
    let fast = fast_root(base, paths)?;
    let prefix = fast.prefix.as_deref();
    let lookup_base = prefix.unwrap_or(base);
    let explicit = explicit_relative_paths(paths, prefix);
    let listed_names = ls_files(&fast.root, UNIGNORED_FILES)?;
    let listed = listed_directories(&listed_names, &explicit, suffixes);
    preload_listed_directories(cache, lookup_base, prefix, &listed);
    let mut files: Vec<String> = paths
        .iter()
        .filter(|p| suffixes.contains(path_suffix(p)))
        .cloned()
        .collect();
    for (directory, names) in &listed {
        extend_listed_directory(lookup_base, prefix, directory, names, cache, &mut files);
    }
    files.sort_unstable();
    files.dedup();
    Some(files)
}

pub(super) fn has_generated(base: &str, files: &[String], outcomes: Option<&FxHashMap<String, Outcome>>) -> bool {
    files
        .iter()
        .filter(|path| {
            outcomes.is_none_or(|outcomes| !matches!(outcomes.get(path.as_str()), Some(Outcome::Checked(_))))
        })
        .any(|path| is_generated_file(base, path))
}
