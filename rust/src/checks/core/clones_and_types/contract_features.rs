use std::path::{Path, PathBuf};

use rustc_hash::FxHashMap;

use crate::contract::{RepoContract, contract_relative, load_contract, matches_glob};

pub fn contract_for(paths: &[String]) -> Option<RepoContract> {
    let anchor = paths.iter().map(PathBuf::from).find(|path| path.exists());
    load_contract(Some(anchor.as_ref().map_or(Path::new("."), PathBuf::as_path))).ok()
}

pub fn isolated_feature(path: &str, contract: Option<&RepoContract>) -> Option<String> {
    let contract = contract?;
    if contract.isolated.is_empty() {
        return None;
    }
    let relative = contract_relative(path, contract.root_dir.as_deref());
    let parts = parts_of(&relative);
    for pattern in &contract.isolated {
        let cleaned = pattern.trim_end_matches('/');
        let pattern_parts = parts_of(cleaned);
        if parts.len() <= pattern_parts.len() {
            continue;
        }
        let prefix = parts[..pattern_parts.len()].join("/");
        if matches_glob(&prefix, cleaned) {
            return Some(prefix);
        }
    }
    None
}

pub fn isolated_features(paths: &[String], record_paths: &[String]) -> FxHashMap<String, Option<String>> {
    let Some(contract) = contract_for(paths) else {
        return FxHashMap::default();
    };
    if contract.isolated.is_empty() {
        return FxHashMap::default();
    }
    record_paths
        .iter()
        .map(|path| (path.clone(), isolated_feature(path, Some(&contract))))
        .collect()
}

fn parts_of(path: &str) -> Vec<&str> {
    path.split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect()
}
