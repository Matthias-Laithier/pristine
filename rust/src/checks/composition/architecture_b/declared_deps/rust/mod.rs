mod imports;
mod macro_modules;
mod manifest;
mod registry;
mod sections;
#[cfg(test)]
mod tests;

use std::sync::Arc;

use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use super::super::common::absolute_path;
use crate::imports::paths::dirname;
use crate::reports::findings::{Finding, Severity};
use crate::reports::outcomes::Outcome;
use imports::{findings, is_rust_source, needs_deps};

type Cache = FxHashMap<String, Option<Arc<CargoDeps>>>;

#[derive(Debug, Default)]
pub(super) struct CargoDeps {
    pub(super) own_crates: FxHashSet<String>,
    pub(super) runtime: FxHashSet<String>,
    pub(super) dev: FxHashSet<String>,
    pub(super) build: FxHashSet<String>,
    pub(super) unlisted_workspace: FxHashSet<String>,
}

impl CargoDeps {
    pub(super) fn finding_for(&self, name: &str) -> Option<(Severity, String)> {
        if self.unlisted_workspace.contains(name) {
            let message =
                format!("inherits '{name}' from a workspace that does not list it in [workspace.dependencies]");
            return Some((Severity::Error, message));
        }
        if self.runtime.contains(name) {
            return None;
        }
        if self.dev.contains(name) {
            let message =
                format!("production code imports dev dependency '{name}'; move it to [dependencies] or remove it");
            return Some((Severity::Error, message));
        }
        if self.build.contains(name) {
            let message =
                format!("production code imports build dependency '{name}'; move it to [dependencies] or remove it");
            return Some((Severity::Warning, message));
        }
        let message = format!("imports undeclared Rust crate '{name}' not listed in Cargo.toml");
        Some((Severity::Warning, message))
    }
}

pub(super) fn check_at_with_outcomes(
    paths: &[String],
    current: &str,
    outcomes: &FxHashMap<String, Outcome>,
) -> Vec<Finding> {
    let mut cache = Cache::default();
    let mut seen: FxHashSet<&str> = FxHashSet::default();
    let work: Vec<(&str, Arc<CargoDeps>)> = paths
        .iter()
        .filter(|path| is_rust_source(path) && seen.insert(path.as_str()))
        .map(|path| (path.as_str(), dirname(path)))
        .filter(|(path, _)| needs_deps(path, outcomes))
        .filter_map(|(path, directory)| {
            let key = absolute_path(current, directory);
            let deps = cache
                .entry(key)
                .or_insert_with(|| sections::find_cargo_deps(directory, current))
                .clone()?;
            Some((path, deps))
        })
        .collect();
    work.par_iter()
        .flat_map_iter(|(path, deps)| findings(path, deps, current, outcomes).into_iter())
        .collect()
}
