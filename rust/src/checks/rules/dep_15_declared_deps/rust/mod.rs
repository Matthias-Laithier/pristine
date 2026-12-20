mod cached;
mod imports;
mod lockfile;
mod macro_modules;
mod manifest;
mod registry;
mod sections;
#[cfg(test)]
pub(super) mod tests;

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::imports::paths::dirname;
use crate::reports::findings::{Finding, Severity};
use crate::reports::outcomes::Outcome;
pub(crate) use cached::extract_rust_dep_facts;
use cached::needs_deps;
use imports::{findings, is_rust_source};
use manifest::{PackageNames, Workspace, WorkspaceCache};
use registry::RegistryState;

#[derive(Debug, Default)]
struct ResolvedRegistryDeps {
    runtime: FxHashSet<String>,
    dev: FxHashSet<String>,
    build: FxHashSet<String>,
}

#[derive(Debug)]
struct LazyRegistryLookup {
    member_dir: String,
    workspace_root: String,
    runtime_packages: Vec<String>,
    dev_packages: Vec<String>,
    build_packages: Vec<String>,
    registry: Arc<RegistryState>,
    resolved: OnceLock<ResolvedRegistryDeps>,
}

impl LazyRegistryLookup {
    fn resolve(&self) -> &ResolvedRegistryDeps {
        self.resolved.get_or_init(|| ResolvedRegistryDeps {
            runtime: self
                .registry
                .resolve_lib_names(&self.member_dir, &self.workspace_root, &self.runtime_packages),
            dev: self
                .registry
                .resolve_lib_names(&self.member_dir, &self.workspace_root, &self.dev_packages),
            build: self
                .registry
                .resolve_lib_names(&self.member_dir, &self.workspace_root, &self.build_packages),
        })
    }
}

#[derive(Debug, Default)]
struct CargoDeps {
    own_crates: FxHashSet<String>,
    runtime: FxHashSet<String>,
    dev: FxHashSet<String>,
    build: FxHashSet<String>,
    unlisted_workspace: FxHashSet<String>,
    registry_lookup: Option<LazyRegistryLookup>,
}

impl CargoDeps {
    fn is_direct_runtime(&self, name: &str) -> bool {
        !self.unlisted_workspace.contains(name) && self.runtime.contains(name)
    }

    fn finding_for(&self, name: &str) -> Option<(Severity, String)> {
        if self.unlisted_workspace.contains(name) {
            let message =
                format!("inherits '{name}' from a workspace that does not list it in [workspace.dependencies]");
            return Some((Severity::Error, message));
        }
        if self.runtime.contains(name) {
            return None;
        }
        let extra = self.registry_lookup.as_ref().map(LazyRegistryLookup::resolve);
        if extra.is_some_and(|resolved| resolved.runtime.contains(name)) {
            return None;
        }
        if self.dev.contains(name) || extra.is_some_and(|resolved| resolved.dev.contains(name)) {
            let message =
                format!("production code imports dev dependency '{name}'; move it to [dependencies] or remove it");
            return Some((Severity::Error, message));
        }
        if self.build.contains(name) || extra.is_some_and(|resolved| resolved.build.contains(name)) {
            let message =
                format!("production code imports build dependency '{name}'; move it to [dependencies] or remove it");
            return Some((Severity::Warning, message));
        }
        let message = format!("imports undeclared Rust crate '{name}' not listed in Cargo.toml");
        Some((Severity::Warning, message))
    }
}

struct CargoResolver {
    registry: Arc<RegistryState>,
    dir_to_manifest: FxHashMap<String, Option<String>>,
    manifest_deps: FxHashMap<String, Option<Arc<CargoDeps>>>,
    workspaces: WorkspaceCache,
    packages: PackageNames,
}

impl CargoResolver {
    fn new(cargo_home: Option<PathBuf>) -> Self {
        Self {
            registry: Arc::new(RegistryState::new(cargo_home)),
            dir_to_manifest: FxHashMap::default(),
            manifest_deps: FxHashMap::default(),
            workspaces: WorkspaceCache::default(),
            packages: PackageNames::default(),
        }
    }

    fn find_cargo_deps(&mut self, directory: &str, current: &str) -> Option<Arc<CargoDeps>> {
        let manifest_dir = manifest::nearest_manifest_dir_cached(directory, current, &mut self.dir_to_manifest)?;
        if let Some(cached) = self.manifest_deps.get(&manifest_dir) {
            return cached.clone();
        }
        let loaded = self.load_manifest_dir(&manifest_dir);
        self.manifest_deps.insert(manifest_dir, loaded.clone());
        loaded
    }

    fn load_manifest_dir(&mut self, manifest_dir: &str) -> Option<Arc<CargoDeps>> {
        let (member_dir, member) = manifest::member_in_manifest_dir(manifest_dir)?;
        let workspace = manifest::find_workspace_cached(&member_dir, &member, &mut self.workspaces);
        let root = workspace
            .as_deref()
            .map_or(member_dir.as_str(), Workspace::root)
            .to_string();
        Some(sections::load_deps(
            &member,
            &member_dir,
            root,
            workspace.as_deref(),
            &mut self.packages,
            Arc::clone(&self.registry),
        ))
    }
}

pub(super) fn check_at_with_outcomes(
    paths: &[String],
    current: &str,
    outcomes: &FxHashMap<String, Outcome>,
) -> Vec<Finding> {
    let mut resolver = CargoResolver::new(registry::cargo_home());
    let mut seen: FxHashSet<&str> = FxHashSet::default();
    let work: Vec<(&str, Arc<CargoDeps>)> = paths
        .iter()
        .filter(|path| is_rust_source(path) && seen.insert(path.as_str()))
        .map(|path| (path.as_str(), dirname(path)))
        .filter(|(path, _)| needs_deps(path, outcomes))
        .filter_map(|(path, directory)| {
            let deps = resolver.find_cargo_deps(directory, current)?;
            Some((path, deps))
        })
        .collect();
    work.par_iter()
        .flat_map_iter(|(path, deps)| findings(path, deps, current, outcomes).into_iter())
        .collect()
}
