use super::super::common::{TestCache, dir_of as path_dir, path_name};
use crate::files::paths::is_ancestor;
use crate::imports::barrels::SCRIPT_INDEX_NAMES;
use crate::imports::edges::ImportEdge;
use rustc_hash::{FxHashMap, FxHashSet};
pub const CHECK_ID: &str = "DEP-9";
pub const PYTHON_INIT: &str = "__init__.py";
pub const FAN_OUT_WARN: usize = 12;
pub const FAN_OUT_ERROR: usize = 20;
pub const HUB_MIN_CA: usize = 8;
pub const HUB_MIN_CE: usize = 5;
pub const HUB_MAX_INSTABILITY: f64 = 0.35;
const COMPOSITION_ROOTS: &[&str] = string_list![
    "main.py" =>, "app.py" =>, "cli.py" =>, "registry.py" =>, "App.tsx" =>, "__main__.py" =>, "routes.py" =>, "router.ts" =>, "router.tsx" =>,
];
pub const SUMMARY: &str = concat!(
    "Measures per-module internal efferent coupling (Ce, excluding intra-package helpers in nested feature directories) and afferent coupling (Ca). ",
    "Warns when Ce > 12, errors when Ce > 20, and warns on unstable hubs (Ca >= 8, Ce >= 5, Ce / (Ca + Ce) > 0.35). Skips tests, pure barrels, and composition roots."
);
pub type CouplingMap = FxHashMap<String, FxHashSet<String>>;
pub type Coupling = (CouplingMap, CouplingMap, CouplingMap);
#[derive(Default)]
struct CouplingSets {
    efferent: CouplingMap,
    afferent: CouplingMap,
    init_afferent: CouplingMap,
    directories: FxHashMap<String, String>,
}
pub fn dir_of(path: &str, cache: &mut FxHashMap<String, String>) -> String {
    if let Some(cached) = cache.get(path) {
        return cached.clone();
    }
    let directory = path_dir(path);
    cache.insert(path.to_string(), directory.clone());
    directory
}
pub fn is_local_package_import(source_dir: &str, target_dir: &str) -> bool {
    if source_dir == "/" || !source_dir.contains('/') {
        return false;
    }
    if target_dir == source_dir {
        return true;
    }
    if source_dir.contains("//")
        || target_dir.contains("//")
        || source_dir.starts_with("./")
        || target_dir.starts_with("./")
    {
        return is_ancestor(source_dir, target_dir);
    }
    target_dir.len() > source_dir.len()
        && target_dir.as_bytes()[source_dir.len()] == b'/'
        && target_dir.starts_with(source_dir)
}
pub fn skips_basename(path: &str) -> bool {
    let name = path_name(path);
    SCRIPT_INDEX_NAMES.contains(&name) || COMPOSITION_ROOTS.contains(&name)
}
fn is_test_edge(edge: &ImportEdge, candidates: &FxHashSet<String>, tests: &mut TestCache) -> bool {
    (!candidates.contains(&edge.source) && tests.is_test(&edge.source))
        || (!candidates.contains(&edge.target) && tests.is_test(&edge.target))
}
fn record_efferent(sets: &mut CouplingSets, edge: &ImportEdge) {
    let source_directory = dir_of(&edge.source, &mut sets.directories);
    let target_directory = dir_of(&edge.target, &mut sets.directories);
    if is_local_package_import(&source_directory, &target_directory) {
        return;
    }
    sets.efferent
        .entry(edge.source.clone())
        .or_default()
        .insert(edge.target.clone());
}
fn record_afferent(sets: &mut CouplingSets, edge: &ImportEdge) {
    if path_name(&edge.source) == PYTHON_INIT {
        sets.init_afferent
            .entry(edge.target.clone())
            .or_default()
            .insert(edge.source.clone());
    } else if !SCRIPT_INDEX_NAMES.contains(&path_name(&edge.source)) {
        sets.afferent
            .entry(edge.target.clone())
            .or_default()
            .insert(edge.source.clone());
    }
}
fn record_edge(sets: &mut CouplingSets, edge: &ImportEdge, candidates: &FxHashSet<String>, tests: &mut TestCache) {
    let source_in = candidates.contains(&edge.source);
    let target_in = candidates.contains(&edge.target);
    if edge.source == edge.target || (!source_in && !target_in) {
        return;
    }
    if is_test_edge(edge, candidates, tests) {
        return;
    }
    if source_in {
        record_efferent(sets, edge);
    }
    if target_in {
        record_afferent(sets, edge);
    }
}
pub fn coupling_sets(edges: &[ImportEdge], candidates: &FxHashSet<String>, tests: &mut TestCache) -> Coupling {
    let mut sets = CouplingSets::default();
    for edge in edges {
        record_edge(&mut sets, edge, candidates, tests);
    }
    (sets.efferent, sets.afferent, sets.init_afferent)
}
pub fn candidate_paths(files: &[String], tests: &mut TestCache) -> Vec<String> {
    let mut seen: FxHashSet<&String> = FxHashSet::default();
    let mut candidates: Vec<String> = Vec::new();
    for path in files {
        if !seen.insert(path) || skips_basename(path) {
            continue;
        }
        if !tests.is_test(path) {
            candidates.push(path.clone());
        }
    }
    candidates.sort();
    candidates
}
