use super::file_facts::{Facts, Outcomes, PACKED_LINE, Sources, is_exempt_directory, is_skipped, outcome_facts};
use super::python_collect::{KnownSettings, collect, settings, settings_rows};
use super::script_facts::extract_script_singletons;
use crate::files::path_roles::TEST_FILE_NAME;
use crate::imports::paths::split;
use crate::imports::repository::roots::nearest_manifest_root;
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
pub const SCRIPT_SUFFIXES: &[&str] = &[".ts", ".tsx", ".js", ".jsx", ".mts", ".cts", ".mjs", ".cjs"];
const EXEMPT_DIRS: &[&str] = &["tests", "migrations", "scripts", "stories", "storybook"];
const DECLARATION_SUFFIXES: &[&str] = &[".d.ts", ".d.mts", ".d.cts"];
pub type Sites = FxHashMap<(String, (String, bool)), FxHashMap<String, usize>>;
pub fn is_script_eligible(path: &str) -> bool {
    let (directory, name) = split(path);
    let lowered = name.to_lowercase();
    if !SCRIPT_SUFFIXES.iter().any(|suffix| lowered.ends_with(suffix))
        || DECLARATION_SUFFIXES.iter().any(|suffix| lowered.ends_with(suffix))
    {
        return false;
    }
    if lowered.contains(".config.") || lowered.contains(".stories.") || TEST_FILE_NAME.is_match(name) {
        return false;
    }
    !is_exempt_directory(directory, EXEMPT_DIRS)
}
fn upsert_site(sites: &mut Sites, root: &str, path: &str, key: (String, bool), line: usize) {
    let modules = sites.entry((root.to_string(), key)).or_default();
    if modules.get(path).is_some_and(|existing| *existing <= line) {
        return;
    }
    modules.insert(path.to_string(), line);
}
fn script_facts_for(path: &str, sources: &Sources, outcomes: &Outcomes) -> (String, Facts) {
    let calls = outcome_facts(outcomes, path).unwrap_or_else(|| extract_script_singletons(sources[path].text()));
    (path.to_string(), calls)
}
pub fn script_singleton_sites(sources: &Sources, outcomes: &Outcomes) -> Sites {
    let mut paths: Vec<String> = sources
        .keys()
        .filter(|path| is_script_eligible(path) && !is_skipped(outcomes, path))
        .cloned()
        .collect();
    paths.sort_unstable();
    let scanned: Vec<(String, Facts)> = paths
        .par_iter()
        .map(|path| script_facts_for(path, sources, outcomes))
        .collect();
    let mut sites = Sites::default();
    let mut roots: FxHashMap<String, String> = FxHashMap::default();
    for (path, calls) in scanned {
        if calls.is_empty() {
            continue;
        }
        let root = roots
            .entry(path.clone())
            .or_insert_with(|| nearest_manifest_root(&path, &["pyproject.toml"]))
            .clone();
        for (key, line) in calls {
            upsert_site(&mut sites, &root, &path, (key, false), line);
        }
    }
    sites
}
fn is_packed(row: &(String, usize)) -> bool {
    row.1 == PACKED_LINE || (row.1 == 0 && row.0.contains('\n'))
}
fn settings_calls(
    path: &str,
    packed: &str,
    names: &FxHashSet<String>,
    known: &KnownSettings,
) -> Vec<(String, bool, usize)> {
    if !names.iter().any(|name| packed.contains(&format!("{name}:"))) {
        return Vec::new();
    }
    let mut calls = Vec::new();
    for row in packed.lines() {
        let parts: Vec<&str> = row.split(':').collect();
        if parts.len() != 3 {
            continue;
        }
        let (target, caller, line) = (parts[0], parts[1], parts[2]);
        if !names.contains(target) {
            continue;
        }
        if !caller.is_empty() && !known.contains(&(path.to_string(), caller.to_string())) {
            continue;
        }
        if let Ok(line) = line.parse::<usize>() {
            calls.push((target.to_string(), true, line));
        }
    }
    calls
}
fn calls_for(
    path: &str,
    items: &Facts,
    names: &FxHashSet<String>,
    known: &KnownSettings,
) -> Vec<(String, bool, usize)> {
    let mut calls: Vec<(String, bool, usize)> = items
        .iter()
        .filter(|row| row.1 > 0 && row.1 != PACKED_LINE)
        .map(|row| (row.0.clone(), false, row.1))
        .collect();
    if let Some(packed) = items.last().filter(|row| is_packed(row)) {
        calls.extend(settings_calls(path, &packed.0, names, known));
    }
    calls
}
fn python_sites(facts: &FxHashMap<String, Facts>) -> Sites {
    let (names, known) = settings(&settings_rows(facts));
    let mut sites = Sites::default();
    let mut roots: FxHashMap<String, String> = FxHashMap::default();
    for (path, items) in facts {
        let calls = calls_for(path, items, &names, &known);
        if calls.is_empty() {
            continue;
        }
        let root = roots
            .entry(path.clone())
            .or_insert_with(|| nearest_manifest_root(path, &["pyproject.toml"]))
            .clone();
        for (key, is_settings, line) in calls {
            upsert_site(&mut sites, &root, path, (key, is_settings), line);
        }
    }
    sites
}
pub fn collect_sites(sources: &Sources, outcomes: &Outcomes, has_python: bool, has_script: bool) -> Sites {
    let mut sites = if has_python {
        python_sites(&collect(sources, outcomes))
    } else {
        Sites::default()
    };
    if has_script {
        for (key, modules) in script_singleton_sites(sources, outcomes) {
            sites.entry(key).or_default().extend(modules);
        }
    }
    sites
}
