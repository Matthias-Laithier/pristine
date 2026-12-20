use rustc_hash::{FxHashMap, FxHashSet};

use crate::imports::barrels::PACKAGE_INIT;
use crate::imports::edges::SourceFile;

const PACKAGE_MAIN: &str = "__main__.py";

fn ancestor_dirs(directory: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(directory).filter(|dir| !dir.is_empty()), |current| {
        match current.rfind('/') {
            Some(index) if index > 0 => Some(&current[..index]),
            _ => None,
        }
    })
}

pub(super) fn parent_inits(
    directory: &str,
    inits: &FxHashSet<String>,
    cache: &mut FxHashMap<String, Vec<String>>,
) -> Vec<String> {
    if let Some(cached) = cache.get(directory) {
        return cached.clone();
    }
    let mut found: Vec<String> = ancestor_dirs(directory)
        .map(|current| format!("{current}/{PACKAGE_INIT}"))
        .filter(|init| inits.contains(init))
        .collect();
    if inits.contains(PACKAGE_INIT) {
        found.push(PACKAGE_INIT.to_string());
    }
    cache.insert(directory.to_string(), found.clone());
    found
}

fn index_by_name(sources: &FxHashMap<String, SourceFile>, by_name: &mut FxHashMap<String, Vec<String>>) {
    if !by_name.is_empty() {
        return;
    }
    let mut paths: Vec<&String> = sources.keys().collect();
    paths.sort();
    for path in paths {
        by_name
            .entry(path.rsplit('/').next().unwrap_or(path).to_string())
            .or_default()
            .push(path.clone());
    }
}

fn matching(by_name: &FxHashMap<String, Vec<String>>, name: &str, target: &str) -> Vec<String> {
    let nested = format!("/{target}");
    by_name
        .get(name)
        .into_iter()
        .flatten()
        .filter(|path| path.as_str() == target || path.ends_with(&nested))
        .cloned()
        .collect()
}

pub(super) fn resolve_module(
    module: &str,
    sources: &FxHashMap<String, SourceFile>,
    by_name: &mut FxHashMap<String, Vec<String>>,
    resolved: &mut FxHashMap<String, Vec<String>>,
) -> Vec<String> {
    if let Some(cached) = resolved.get(module) {
        return cached.clone();
    }
    index_by_name(sources, by_name);
    let relative = module.replace('.', "/");
    let last = module.rsplit('.').next().unwrap_or(module);
    let mut found = matching(by_name, &format!("{last}.py"), &format!("{relative}.py"));
    found.extend(matching(by_name, PACKAGE_MAIN, &format!("{relative}/{PACKAGE_MAIN}")));
    resolved.insert(module.to_string(), found.clone());
    found
}
