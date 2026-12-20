use super::definition::{
    CheckedDirs, FacadeCache, FacadeDir, FacadeKind, PYTHON_INIT, Potential, ROOT_DIRS, Sources, dir_of, private_owner,
    pure_parents,
};
use crate::checks::composition::architecture_a::common::{TestCache, path_name};
use crate::imports::barrels::SCRIPT_INDEX_NAMES;
use crate::imports::paths::dirname;
use rustc_hash::FxHashMap;
pub struct DstInfo {
    pub ddir: String,
    pub owner: Option<String>,
    pub cdirs: Vec<FacadeDir>,
    pub kind: FacadeKind,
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
fn pure_dir_facades(target: &str, potential: &Potential, kind: FacadeKind) -> Vec<FacadeDir> {
    pure_parents(target)
        .iter()
        .rev()
        .filter_map(|directory| facade_entry(directory, potential.get(&(directory.clone(), kind))))
        .collect()
}
fn unvisited_chain(start: &str, cache: &FacadeCache, kind: FacadeKind) -> (String, Vec<String>) {
    let mut missing: Vec<String> = Vec::new();
    let mut directory = start.to_string();
    while directory != "." && !cache.contains_key(&(directory.clone(), kind)) {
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
    kind: FacadeKind,
) -> Vec<FacadeDir> {
    if target.contains("//") || target.starts_with('/') || target.starts_with("./") {
        return pure_dir_facades(target, potential, kind);
    }
    let (base, missing) = unvisited_chain(start, cache, kind);
    let mut dirs = cache.get(&(base, kind)).cloned().unwrap_or_default();
    for directory in missing.iter().rev() {
        if let Some(entry) = facade_entry(directory, potential.get(&(directory.clone(), kind))) {
            dirs.push(entry);
        }
        cache.insert((directory.clone(), kind), dirs.clone());
    }
    dirs
}
fn facade_kind(name: &str) -> Option<FacadeKind> {
    match name {
        PYTHON_INIT => Some(FacadeKind::Python),
        "mod.rs" | "lib.rs" => Some(FacadeKind::Rust),
        name if SCRIPT_INDEX_NAMES.contains(&name) => Some(FacadeKind::Script),
        _ => None,
    }
}

fn missing_python_sibling(sources: &Sources, directory: &str, kind: FacadeKind) -> bool {
    if kind != FacadeKind::Python {
        return false;
    }
    let parent = dirname(directory);
    let sibling = if parent.is_empty() {
        String::from(PYTHON_INIT)
    } else {
        format!("{parent}/{PYTHON_INIT}")
    };
    !sources.contains_key(&sibling)
}

pub fn potential_facades(sources: &Sources, checked: &CheckedDirs, tests: &mut TestCache) -> Potential {
    let mut potential: Potential = FxHashMap::default();
    for path in sources.keys() {
        let Some(kind) = facade_kind(path_name(path)) else {
            continue;
        };
        let directory = dir_of(path);
        let root = kind != FacadeKind::Rust && ROOT_DIRS.contains(&directory.as_str());
        if root
            || (!checked.contains_key(path) && tests.is_test(path))
            || missing_python_sibling(sources, &directory, kind)
        {
            continue;
        }
        potential.entry((directory, kind)).or_default().push(path.clone());
    }
    potential
}
fn dst_kind(path: &str) -> FacadeKind {
    match path.rsplit_once('.').map(|(_, suffix)| suffix) {
        Some("py") => FacadeKind::Python,
        Some("rs") => FacadeKind::Rust,
        _ => FacadeKind::Script,
    }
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
    let kind = dst_kind(dst);
    let cdirs = if potential.is_empty() {
        Vec::new()
    } else {
        dir_facades(&ddir, dst, potential, facades, kind)
    };
    let owner = private_owner(dst);
    let double_slash = dst.contains("//") || dst.starts_with("./");
    (owner.is_some() || !cdirs.is_empty()).then_some(DstInfo {
        ddir,
        owner,
        cdirs,
        kind,
        double_slash,
    })
}
