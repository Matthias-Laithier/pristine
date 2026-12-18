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
type PathsByExtension<'a> = FxHashMap<&'a str, Vec<String>>;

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

fn barrel_key<'a>(path: &'a str, index_name: &str, with_slash: &str) -> Option<&'a str> {
    if path == index_name {
        return Some("");
    }
    let stem = path.strip_suffix(with_slash)?;
    Some(if stem.is_empty() { "/" } else { stem })
}

fn index_ext_barrels(index: &mut TargetIndex, extension: &str, paths: &[String]) {
    let index_name = format!("{INDEX_MODULE}{extension}");
    let with_slash = format!("/{index_name}");
    for path in paths {
        let Some(key) = barrel_key(path, &index_name, &with_slash) else {
            continue;
        };
        index.entry(key.to_string()).or_insert_with(|| path.clone());
    }
}

fn index_compiled_source(index: &mut TargetIndex, by_ext: &PathsByExtension<'_>, compiled: &str, source: &str) {
    for path in &by_ext[source] {
        let stem = &path[..path.len().saturating_sub(source.len())];
        index.entry(format!("{stem}{compiled}")).or_insert_with(|| path.clone());
    }
}

fn index_compiled_sources(index: &mut TargetIndex, by_ext: &PathsByExtension<'_>) {
    for &(compiled, sources) in COMPILED_TO_SOURCE_SUFFIXES {
        for &source in sources {
            index_compiled_source(index, by_ext, compiled, source);
        }
    }
}

fn collect_known_paths(known_paths: &FxHashSet<String>, index: &mut TargetIndex, by_ext: &mut PathsByExtension<'_>) {
    let mut sorted: Vec<&String> = known_paths.iter().collect();
    sorted.sort_unstable();
    for path in sorted {
        let Some(paths) = by_ext.get_mut(path_suffix(path)) else {
            continue;
        };
        index.insert(path.clone(), path.clone());
        paths.push(path.clone());
    }
}

fn index_stems(index: &mut TargetIndex, extension: &str, paths: &[String]) {
    for path in paths {
        let stem = &path[..path.len().saturating_sub(extension.len())];
        index.entry(stem.to_string()).or_insert_with(|| path.clone());
    }
}

pub fn build_target_index(known_paths: &FxHashSet<String>) -> FxHashMap<String, String> {
    let mut index = FxHashMap::default();
    let mut by_ext: FxHashMap<&str, Vec<String>> = SCRIPT_SUFFIXES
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
