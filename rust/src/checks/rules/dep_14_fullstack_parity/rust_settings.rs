use std::collections::BTreeMap;

use rayon::prelude::*;
use rustc_hash::FxHashMap;

use super::mounts::{CHECK_ID, Checked, Modules, Outcomes, Roots, RustFacts, RustFactsMap, is_skipped};
use crate::checks::composition::architecture_b::common::absolute_path;
use crate::checks::composition::architecture_b::rust_backend::backend_for_source;
use crate::imports::edges::SourceFile;
use crate::imports::repository::roots::{RootCaches, nearest_manifest_root_with};
use crate::reports::findings::{Finding, Severity};

pub(super) fn collect_rust_facts(sources: &FxHashMap<String, SourceFile>, outcomes: &Outcomes) -> RustFactsMap {
    let mut paths: Vec<String> = sources
        .keys()
        .filter(|path| path.ends_with(".rs") && !is_skipped(outcomes, path))
        .cloned()
        .collect();
    paths.sort_unstable();
    let scanned: Vec<(String, Option<RustFacts>)> = paths
        .par_iter()
        .map(|path| {
            (
                path.clone(),
                backend_for_source(path, &sources[path], outcomes.get(path)),
            )
        })
        .collect();
    scanned
        .into_iter()
        .filter_map(|(path, facts)| facts.map(|facts| (path, facts)))
        .collect()
}

pub(super) fn rust_backend_paths(facts: &RustFactsMap) -> Modules {
    facts
        .values()
        .flat_map(|info| info.routes.iter().map(|route| route.path.clone()))
        .collect()
}

pub(super) fn rust_roots(facts: &RustFactsMap, current: &str) -> Roots {
    let with_env: Vec<&String> = facts
        .iter()
        .filter(|(_, info)| !info.env_keys.is_empty())
        .map(|(path, _)| path)
        .collect();
    if with_env.len() < 2 {
        return Roots::new();
    }
    let mut caches = RootCaches::default();
    with_env
        .into_iter()
        .map(|path| {
            let root = nearest_manifest_root_with(&absolute_path(current, path), &["Cargo.toml"], Some(&mut caches));
            (path.clone(), root)
        })
        .collect()
}

fn rust_setting_finding(path: &str, line: usize, raw: &str, files: &BTreeMap<String, (usize, String)>) -> Finding {
    let others = files
        .keys()
        .filter(|other| other.as_str() != path)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    Finding::code(
        path,
        line,
        CHECK_ID,
        Severity::Warning,
        format!("environment variable '{raw}' is also read in {others}; consolidate env settings"),
    )
}

pub(super) fn rust_settings_findings(facts: &RustFactsMap, roots: &Roots, checked: &Checked) -> Vec<Finding> {
    if roots.len() < 2 {
        return Vec::new();
    }
    let mut by_key: BTreeMap<(String, String), BTreeMap<String, (usize, String)>> = BTreeMap::new();
    for (path, info) in facts {
        for (key, entry) in &info.env_keys {
            by_key
                .entry((roots[path].clone(), key.clone()))
                .or_default()
                .insert(path.clone(), entry.clone());
        }
    }
    by_key
        .values()
        .filter(|files| files.len() > 1)
        .flat_map(|files| {
            files
                .iter()
                .filter(|(path, _)| checked.contains(*path))
                .map(|(path, (line, raw))| rust_setting_finding(path, *line, raw, files))
        })
        .collect()
}
