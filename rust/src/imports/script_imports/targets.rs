use rustc_hash::{FxHashMap, FxHashSet};

use crate::imports::paths::{join, normpath, path_suffix, splitext};

pub const SCRIPT_SUFFIXES: &[&str] = &[".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".mts", ".cts"];
pub const INDEX_MODULE: &str = "index";

const COMPILED_TO_SOURCE_SUFFIXES: &[(&str, &[&str])] = &[
    (".js", &[".ts", ".tsx"]),
    (".jsx", &[".tsx"]),
    (".mjs", &[".mts"]),
    (".cjs", &[".cts"]),
];

type TargetIndex = FxHashMap<String, String>;
type PathsByExtension<'a> = FxHashMap<&'a str, Vec<&'a str>>;

pub fn fast_norm(directory: &str, specifier: &str) -> String {
    normpath(&join(directory, specifier))
}

pub fn candidate_paths(target: &str) -> Vec<String> {
    let (stem, suffix) = splitext(target);
    let mut candidates = Vec::with_capacity(2 + 2 * SCRIPT_SUFFIXES.len());
    if SCRIPT_SUFFIXES.contains(&suffix) {
        candidates.push(target.to_string());
    }
    candidates.extend(SCRIPT_SUFFIXES.iter().map(|extension| format!("{target}{extension}")));
    candidates.extend(
        SCRIPT_SUFFIXES
            .iter()
            .map(|extension| join(target, &format!("{INDEX_MODULE}{extension}"))),
    );
    if let Some(&(_, sources)) = COMPILED_TO_SOURCE_SUFFIXES
        .iter()
        .find(|(compiled, _)| *compiled == suffix)
    {
        candidates.extend(sources.iter().map(|source| format!("{stem}{source}")));
    }
    candidates
}

fn barrel_key<'a>(path: &'a str, extension: &str) -> Option<&'a str> {
    let without_ext = path.strip_suffix(extension)?;
    let before_index = without_ext.strip_suffix(INDEX_MODULE)?;
    if before_index.is_empty() {
        return Some("");
    }
    let stem = before_index.strip_suffix('/')?;
    Some(if stem.is_empty() { "/" } else { stem })
}

fn index_ext_barrels(index: &mut TargetIndex, extension: &str, paths: &[&str]) {
    for &path in paths {
        let Some(key) = barrel_key(path, extension) else {
            continue;
        };
        index.entry(key.to_string()).or_insert_with(|| path.to_string());
    }
}

fn index_compiled_source(index: &mut TargetIndex, by_ext: &PathsByExtension<'_>, compiled: &str, source: &str) {
    for &path in &by_ext[source] {
        let stem = &path[..path.len().saturating_sub(source.len())];
        let mut key = String::with_capacity(stem.len() + compiled.len());
        key.push_str(stem);
        key.push_str(compiled);
        index.entry(key).or_insert_with(|| path.to_string());
    }
}

fn index_compiled_sources(index: &mut TargetIndex, by_ext: &PathsByExtension<'_>) {
    for &(compiled, sources) in COMPILED_TO_SOURCE_SUFFIXES {
        for &source in sources {
            index_compiled_source(index, by_ext, compiled, source);
        }
    }
}

fn collect_known_paths<'a>(
    known_paths: &'a FxHashSet<String>,
    index: &mut TargetIndex,
    by_ext: &mut PathsByExtension<'a>,
) {
    let mut sorted: Vec<&str> = known_paths.iter().map(String::as_str).collect();
    sorted.sort_unstable();
    for path in sorted {
        let Some(paths) = by_ext.get_mut(path_suffix(path)) else {
            continue;
        };
        index.insert(path.to_string(), path.to_string());
        paths.push(path);
    }
}

fn index_stems(index: &mut TargetIndex, extension: &str, paths: &[&str]) {
    for &path in paths {
        let stem = &path[..path.len().saturating_sub(extension.len())];
        index.entry(stem.to_string()).or_insert_with(|| path.to_string());
    }
}

pub fn build_target_index(known_paths: &FxHashSet<String>) -> FxHashMap<String, String> {
    let mut index = FxHashMap::with_capacity_and_hasher(known_paths.len() * 3, Default::default());
    let mut by_ext: PathsByExtension<'_> = SCRIPT_SUFFIXES
        .iter()
        .map(|extension| (*extension, Vec::new()))
        .collect();
    collect_known_paths(known_paths, &mut index, &mut by_ext);
    for extension in SCRIPT_SUFFIXES {
        index_stems(&mut index, extension, &by_ext[extension]);
    }
    for extension in SCRIPT_SUFFIXES {
        index_ext_barrels(&mut index, extension, &by_ext[extension]);
    }
    index_compiled_sources(&mut index, &by_ext);
    index
}
