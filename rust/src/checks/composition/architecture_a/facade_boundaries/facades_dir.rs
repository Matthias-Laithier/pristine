use super::super::common::TestCache;
use super::super::common::path_name;
use super::definition::{
    CheckedDirs, FacadeCache, FacadeDir, PYTHON_INIT, Potential, ROOT_DIRS, Sources, dir_of, private_owner,
    pure_parents,
};
use crate::imports::barrels::SCRIPT_INDEX_NAMES;
use crate::imports::paths::dirname;
use rustc_hash::FxHashMap;
pub struct DstInfo {
    pub ddir: String,
    pub owner: Option<String>,
    pub cdirs: Vec<FacadeDir>,
    pub is_python: bool,
    pub double_slash: bool,
}
fn facade_entry(directory: &str, paths: Option<&Vec<String>>) -> Option<FacadeDir> {
    let paths = paths?;
    let only = match paths.as_slice() {
        [only] => only.clone(),
        _ => String::new(),
    };
    Some((directory.to_string(), format!("{directory}/"), only))
}
fn pure_dir_facades(target: &str, potential: &Potential, python: bool) -> Vec<FacadeDir> {
    pure_parents(target)
        .iter()
        .rev()
        .filter_map(|directory| facade_entry(directory, potential.get(&(directory.clone(), python))))
        .collect()
}
fn unvisited_chain(start: &str, cache: &FacadeCache, python: bool) -> (String, Vec<String>) {
    let mut missing: Vec<String> = Vec::new();
    let mut directory = start.to_string();
    while directory != "." && !cache.contains_key(&(directory.clone(), python)) {
        missing.push(directory.clone());
        directory = dir_of(&directory);
        if missing.len() > 10_000 {
            break;
        }
    }
    (directory, missing)
}
pub fn dir_facades(
    start: &str,
    target: &str,
    potential: &Potential,
    cache: &mut FacadeCache,
    python: bool,
) -> Vec<FacadeDir> {
    if target.contains("//") || target.starts_with('/') || target.starts_with("./") {
        return pure_dir_facades(target, potential, python);
    }
    let (base, missing) = unvisited_chain(start, cache, python);
    let mut dirs = cache.get(&(base, python)).cloned().unwrap_or_default();
    for directory in missing.iter().rev() {
        if let Some(entry) = facade_entry(directory, potential.get(&(directory.clone(), python))) {
            dirs.push(entry);
        }
        cache.insert((directory.clone(), python), dirs.clone());
    }
    dirs
}
pub fn potential_facades(sources: &Sources, checked: &CheckedDirs, tests: &mut TestCache) -> Potential {
    let mut potential: Potential = FxHashMap::default();
    for path in sources.keys() {
        let name = path_name(path);
        let python = name == PYTHON_INIT;
        if !SCRIPT_INDEX_NAMES.contains(&name) && !python {
            continue;
        }
        let directory = dir_of(path);
        if ROOT_DIRS.contains(&directory.as_str()) || (!checked.contains_key(path) && tests.is_test(path)) {
            continue;
        }
        let parent = if python { dirname(&directory) } else { "" };
        let sibling_init = if parent.is_empty() {
            String::from(PYTHON_INIT)
        } else {
            format!("{parent}/{PYTHON_INIT}")
        };
        if !python || sources.contains_key(&sibling_init) {
            potential.entry((directory, python)).or_default().push(path.clone());
        }
    }
    potential
}
pub fn dst_info(
    dst: &str,
    checked: &CheckedDirs,
    tests: &mut TestCache,
    potential: &Potential,
    facades: &mut FacadeCache,
) -> Option<DstInfo> {
    if !checked.contains_key(dst) && tests.is_test(dst) {
        return None;
    }
    let ddir = checked.get(dst).cloned().unwrap_or_else(|| dir_of(dst));
    let is_python = dst.ends_with(".py");
    let cdirs = if potential.is_empty() {
        Vec::new()
    } else {
        dir_facades(&ddir, dst, potential, facades, is_python)
    };
    let owner = private_owner(dst);
    let double_slash = dst.contains("//") || dst.starts_with("./");
    (owner.is_some() || !cdirs.is_empty()).then_some(DstInfo {
        ddir,
        owner,
        cdirs,
        is_python,
        double_slash,
    })
}
