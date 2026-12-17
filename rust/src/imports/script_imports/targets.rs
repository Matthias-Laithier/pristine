//! Script import target candidates and the resolved-target index.

use rustc_hash::{FxHashMap, FxHashSet};

use crate::imports::paths::{join, normpath, splitext};

pub const SCRIPT_SUFFIXES: &[&str] = &[".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".mts", ".cts"];
pub const INDEX_MODULE: &str = "index";

const COMPILED_TO_SOURCE_SUFFIXES: &[(&str, &[&str])] = &[
    (".js", &[".ts", ".tsx"]),
    (".jsx", &[".tsx"]),
    (".mjs", &[".mts"]),
    (".cjs", &[".cts"]),
];

pub fn fast_norm(directory: &str, specifier: &str) -> String {
    if directory.is_empty() || specifier.starts_with('/') {
        return normpath(specifier);
    }
    let prefix = if directory.ends_with('/') {
        directory.to_string()
    } else {
        format!("{directory}/")
    };
    normpath(&format!("{prefix}{specifier}"))
}

pub fn candidate_paths(target: &str) -> Vec<String> {
    let (stem, suffix) = splitext(target);
    let mut candidates = Vec::with_capacity(2 + 2 * SCRIPT_SUFFIXES.len());
    if SCRIPT_SUFFIXES.contains(&suffix) {
        candidates.push(target.to_string());
    }
    for extension in SCRIPT_SUFFIXES {
        candidates.push(format!("{target}{extension}"));
    }
    for extension in SCRIPT_SUFFIXES {
        candidates.push(join(target, &format!("{INDEX_MODULE}{extension}")));
    }
    if let Some(&(_, sources)) = COMPILED_TO_SOURCE_SUFFIXES
        .iter()
        .find(|(compiled, _)| *compiled == suffix)
    {
        for &source in sources {
            candidates.push(format!("{stem}{source}"));
        }
    }
    candidates
}

fn script_suffix(path: &str) -> &str {
    let Some(dot) = path.rfind('.') else {
        return "";
    };
    let slash = path.rfind('/').map(|slash| slash as isize).unwrap_or(-1);
    if (dot as isize) <= slash + 1 {
        return "";
    }
    if path.as_bytes()[(slash + 1) as usize] == b'.' {
        splitext(path).1
    } else {
        &path[dot..]
    }
}

fn index_ext_barrels(index: &mut FxHashMap<String, String>, extension: &str, paths: &[String]) {
    let index_name = format!("{INDEX_MODULE}{extension}");
    let with_slash = format!("/{index_name}");
    let trim = with_slash.len();
    for path in paths {
        if path.ends_with(&with_slash) {
            let stem = &path[..path.len() - trim];
            let key = if stem.is_empty() { "/" } else { stem };
            index.entry(key.to_string()).or_insert_with(|| path.clone());
        } else if path == &index_name {
            index.entry(String::new()).or_insert_with(|| path.clone());
        }
    }
}

fn index_compiled_sources(index: &mut FxHashMap<String, String>, by_ext: &FxHashMap<&str, Vec<String>>) {
    for &(compiled, sources) in COMPILED_TO_SOURCE_SUFFIXES {
        for &source in sources {
            let Some(paths) = by_ext.get(source) else {
                continue;
            };
            let trim = source.len();
            for path in paths {
                let stem = &path[..path.len().saturating_sub(trim)];
                index.entry(format!("{stem}{compiled}")).or_insert_with(|| path.clone());
            }
        }
    }
}

pub fn build_target_index(known_paths: &FxHashSet<String>) -> FxHashMap<String, String> {
    let mut index = FxHashMap::default();
    let mut by_ext: FxHashMap<&str, Vec<String>> = SCRIPT_SUFFIXES
        .iter()
        .map(|extension| (*extension, Vec::new()))
        .collect();
    let mut sorted: Vec<&String> = known_paths.iter().collect();
    sorted.sort_unstable();
    for path in sorted {
        let extension = script_suffix(path);
        if let Some(paths) = by_ext.get_mut(extension) {
            index.insert(path.clone(), path.clone());
            paths.push(path.clone());
        }
    }
    for extension in SCRIPT_SUFFIXES {
        let extension_len = extension.len();
        if let Some(paths) = by_ext.get(extension) {
            for path in paths {
                let stem = &path[..path.len().saturating_sub(extension_len)];
                index.entry(stem.to_string()).or_insert_with(|| path.clone());
            }
        }
    }
    for extension in SCRIPT_SUFFIXES {
        if let Some(paths) = by_ext.get(extension) {
            index_ext_barrels(&mut index, extension, paths);
        }
    }
    index_compiled_sources(&mut index, &by_ext);
    index
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_norm_is_posix_relative_to_directory() {
        assert_eq!(fast_norm("src/app", "./util"), "src/app/util");
        assert_eq!(fast_norm("src/app/", "../util"), "src/util");
        assert_eq!(fast_norm("", "./util"), "util");
        assert_eq!(fast_norm("src", "/abs/./file"), "/abs/file");
    }

    #[test]
    fn candidate_paths_order_matches_python() {
        assert_eq!(
            candidate_paths("src/app"),
            vec![
                "src/app.ts",
                "src/app.tsx",
                "src/app.js",
                "src/app.jsx",
                "src/app.mjs",
                "src/app.cjs",
                "src/app.mts",
                "src/app.cts",
                "src/app/index.ts",
                "src/app/index.tsx",
                "src/app/index.js",
                "src/app/index.jsx",
                "src/app/index.mjs",
                "src/app/index.cjs",
                "src/app/index.mts",
                "src/app/index.cts",
            ]
        );
        assert_eq!(candidate_paths("a.js")[0], "a.js");
        assert!(candidate_paths("a.js").contains(&"a.ts".to_string()));
        assert!(candidate_paths("x.jsx").contains(&"x.tsx".to_string()));
        assert!(candidate_paths("x.mjs").contains(&"x.mts".to_string()));
    }

    #[test]
    fn target_index_maps_exact_stems_barrels_and_compiled_sources() {
        let known: FxHashSet<String> = [
            "src/app.ts",
            "src/util/index.ts",
            "src/legacy.js",
            "src/compiled.ts",
            "src/view.tsx",
            "README.md",
        ]
        .iter()
        .map(|path| path.to_string())
        .collect();
        let index = build_target_index(&known);
        assert_eq!(index.get("src/app.ts").map(String::as_str), Some("src/app.ts"));
        assert_eq!(index.get("src/app").map(String::as_str), Some("src/app.ts"));
        assert_eq!(index.get("src/util").map(String::as_str), Some("src/util/index.ts"));
        assert_eq!(index.get("src/legacy").map(String::as_str), Some("src/legacy.js"));
        assert_eq!(
            index.get("src/compiled.js").map(String::as_str),
            Some("src/compiled.ts")
        );
        assert_eq!(index.get("src/view.jsx").map(String::as_str), Some("src/view.tsx"));
        assert_eq!(index.get("src/view").map(String::as_str), Some("src/view.tsx"));
        assert!(!index.contains_key("README"));
    }

    #[test]
    fn target_index_handles_root_index_barrel() {
        let known: FxHashSet<String> = ["index.ts"].iter().map(|path| path.to_string()).collect();
        let index = build_target_index(&known);
        assert_eq!(index.get("").map(String::as_str), Some("index.ts"));
        assert!(!index.contains_key("/"));
    }
}
