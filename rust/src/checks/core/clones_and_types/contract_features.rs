//! Isolated-feature mapping shared by STR-22 and STR-23.

use std::path::PathBuf;

use rustc_hash::FxHashMap;

use crate::contract::{RepoContract, contract_relative, load_contract, matches_glob};

/// `_contract_for` / `_isolated_features`: the first existing path anchors the
/// contract lookup, and contract errors disable the feature instead of
/// failing the check.
pub fn contract_for(paths: &[String]) -> Option<RepoContract> {
    let anchor = paths
        .iter()
        .map(PathBuf::from)
        .find(|path| path.exists())
        .unwrap_or_else(|| PathBuf::from("."));
    load_contract(Some(anchor.as_path())).ok()
}

fn parts_of(path: &str) -> Vec<&str> {
    path.split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect()
}

/// `_isolated_feature`: the first isolated pattern whose prefix contains the
/// path, excluding the path itself.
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

/// `_isolated_features`: every record path mapped to its isolated prefix.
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::Contract;

    fn contract(isolated: &[&str], root: &str) -> Contract {
        Contract {
            root_dir: Some(root.to_string()),
            isolated: isolated.iter().map(|value| (*value).to_string()).collect(),
            ..Contract::default()
        }
    }

    #[test]
    fn isolated_features_match_prefixes_only() {
        let _guard = crate::TEST_CWD_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let root = std::env::current_dir().expect("cwd");
        let root = std::fs::canonicalize(&root).unwrap_or(root);
        let contract = contract(&["features/*"], &root.to_string_lossy());
        assert_eq!(
            isolated_feature("features/billing/invoices.py", Some(&contract)),
            Some("features/billing".to_string())
        );
        assert_eq!(isolated_feature("src/app.py", Some(&contract)), None);
        assert_eq!(isolated_feature("features", Some(&contract)), None);
        assert_eq!(isolated_feature("features/billing/invoices.py", None), None);
    }

    #[test]
    fn empty_contracts_map_nothing() {
        let _guard = crate::TEST_CWD_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let contract = contract(&[], "/repo");
        assert_eq!(isolated_feature("features/billing/x.py", Some(&contract)), None);
        assert!(isolated_features(&["src/a.py".to_string()], &["src/a.py".to_string()]).is_empty());
    }
}
