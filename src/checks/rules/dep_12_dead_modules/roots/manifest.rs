use std::collections::BTreeMap;
use std::path::Path;

use rayon::prelude::*;

use super::git::discover_manifest_entries;
use super::parse::{expand_script_targets, parse_pyproject, parse_script_manifest};
use super::{PYTHON_INIT, PathSet, Sources};
use crate::checks::composition::architecture_b::common::absolute_path;
use crate::contract::{contract_relative, load_contract, matches_glob};
use crate::imports::paths::basename;
use crate::imports::script_imports::targets::candidate_paths;

pub(crate) use super::python_roots::find_python_content_roots;

fn contract_roots(paths: &[String], sources: &Sources, current: &str) -> PathSet {
    let start = paths
        .iter()
        .map(|path| absolute_path(current, path))
        .find(|path| Path::new(path).exists())
        .unwrap_or_else(|| current.to_string());
    let Ok(contract) = load_contract(Some(Path::new(&start))) else {
        return PathSet::new();
    };
    if contract.entrypoints.is_empty() {
        return PathSet::new();
    }
    sources
        .keys()
        .filter(|path| {
            let absolute = absolute_path(current, path);
            let relative = contract_relative(&absolute, contract.root_dir.as_deref());
            contract
                .entrypoints
                .iter()
                .any(|pattern| matches_glob(&relative, pattern))
        })
        .cloned()
        .collect()
}

type Targets = BTreeMap<String, Vec<(String, String)>>;

fn matches_any(path: &str, targets: Option<&[(String, String)]>) -> bool {
    targets.is_some_and(|targets| {
        targets
            .iter()
            .any(|(exact, suffix)| path == exact || path.ends_with(suffix))
    })
}

fn targets_for<'a>(path: &str, files: &'a Targets, inits: &'a Targets) -> Option<&'a [(String, String)]> {
    let name = basename(path);
    if name != PYTHON_INIT {
        return files.get(name).map(Vec::as_slice);
    }
    let slash = path.rfind('/').filter(|slash| *slash > 0)?;
    let parent_start = path[..slash].rfind('/').map_or(0, |index| index + 1);
    inits.get(&path[parent_start..slash]).map(Vec::as_slice)
}

fn match_py_modules(sources: &Sources, modules: &PathSet) -> PathSet {
    let mut file_targets = Targets::new();
    let mut init_targets = Targets::new();
    for module in modules {
        let relative = module.replace('.', "/");
        let last = module.rsplit('.').next().unwrap_or(module);
        file_targets
            .entry(format!("{last}.py"))
            .or_default()
            .push((format!("{relative}.py"), format!("/{relative}.py")));
        init_targets.entry(last.to_string()).or_default().push((
            format!("{relative}/{PYTHON_INIT}"),
            format!("/{relative}/{PYTHON_INIT}"),
        ));
    }
    sources
        .keys()
        .filter(|path| path.ends_with(".py"))
        .filter(|path| matches_any(path, targets_for(path, &file_targets, &init_targets)))
        .cloned()
        .collect()
}

fn read_manifest_entry(entry: &super::ManifestEntry) -> Option<(bool, Vec<String>)> {
    let text = std::fs::read_to_string(&entry.path).ok()?;
    if entry.name == "pyproject.toml" {
        return Some((true, parse_pyproject(&text)));
    }
    let items = parse_script_manifest(&text, &entry.name);
    Some((false, expand_script_targets(&items, &entry.relative_dir)))
}

pub(crate) fn manifest_roots(paths: &[String], sources: &Sources, current: &str) -> PathSet {
    let entries = discover_manifest_entries(paths, sources, current);
    let parsed: Vec<(bool, Vec<String>)> = if entries.len() >= 8 {
        entries.par_iter().filter_map(read_manifest_entry).collect()
    } else {
        entries.iter().filter_map(read_manifest_entry).collect()
    };
    let mut python_modules = PathSet::new();
    let mut script_targets = Vec::new();
    for (is_py, items) in parsed {
        if is_py {
            python_modules.extend(items);
        } else {
            script_targets.extend(items);
        }
    }
    let mut manifest = contract_roots(paths, sources, current);
    manifest.extend(match_py_modules(sources, &python_modules));
    manifest.extend(script_targets.iter().filter_map(|target| {
        candidate_paths(target)
            .into_iter()
            .find(|candidate| sources.contains_key(candidate))
    }));
    manifest
}
