#[cfg(test)]
use std::path::Path;
use std::sync::{Arc, OnceLock};

use rustc_hash::FxHashSet;

#[cfg(test)]
use super::CargoResolver;
use super::manifest::{self, PackageNames, Workspace};
use super::registry::{self, RegistryState};
use super::{CargoDeps, LazyRegistryLookup};
use crate::imports::paths::join;

const DEPENDENCY_SECTIONS: &[&str] = &["dependencies", "dev-dependencies", "build-dependencies"];

#[derive(Debug, Default)]
struct DependencySection {
    names: FxHashSet<String>,
    inherited: FxHashSet<String>,
    registry_packages: FxHashSet<String>,
}

impl DependencySection {
    fn extend(
        &mut self,
        table: Option<&toml::Table>,
        member_dir: &str,
        workspace: Option<&Workspace>,
        packages: &mut PackageNames,
    ) {
        let Some(table) = table else {
            return;
        };
        for (key, value) in table {
            if manifest::inherits_workspace(value) {
                self.inherited.insert(manifest::crate_name(key));
            }
            let (base, value) = dependency_value(key, value, member_dir, workspace);
            self.names.insert(dependency_extern_name(key, base, value, packages));
            self.record_registry_dependency(key, value);
        }
    }

    fn record_registry_dependency(&mut self, key: &str, value: &toml::Value) {
        let Some(package) = registry::registry_package_name(key, value) else {
            return;
        };
        if let Some(known) = registry::known_lib_name(package) {
            self.names.insert(known);
        }
        self.registry_packages.insert(package.to_string());
    }
}

fn dependency_value<'a>(
    key: &str,
    value: &'a toml::Value,
    member_dir: &'a str,
    workspace: Option<&'a Workspace>,
) -> (&'a str, &'a toml::Value) {
    if manifest::inherits_workspace(value)
        && let Some(workspace) = workspace
        && let Some(inherited) = workspace.dependency(key)
    {
        return inherited;
    }
    (member_dir, value)
}

fn dependency_extern_name(key: &str, base: &str, value: &toml::Value, packages: &mut PackageNames) -> String {
    let path = value
        .as_table()
        .and_then(|entry| entry.get("path"))
        .and_then(toml::Value::as_str);
    path.and_then(|path| manifest::package_extern_name(&join(base, path), packages))
        .unwrap_or_else(|| manifest::crate_name(key))
}

#[cfg(test)]
pub(super) fn find_cargo_deps_with_cargo_home(
    directory: &str,
    current: &str,
    cargo_home: Option<&Path>,
) -> Option<Arc<CargoDeps>> {
    let mut resolver = CargoResolver::new(cargo_home.map(Path::to_path_buf));
    resolver.find_cargo_deps(directory, current)
}

fn unlisted_workspace(runtime: &DependencySection, workspace: Option<&Workspace>) -> FxHashSet<String> {
    workspace.map_or_else(FxHashSet::default, |workspace| {
        runtime.inherited.difference(&workspace.names).cloned().collect()
    })
}

fn build_registry_lookup(
    member_dir: &str,
    workspace_root: String,
    runtime_packages: FxHashSet<String>,
    dev_packages: FxHashSet<String>,
    build_packages: FxHashSet<String>,
    registry: Arc<RegistryState>,
) -> Option<LazyRegistryLookup> {
    if runtime_packages.is_empty() && dev_packages.is_empty() && build_packages.is_empty() {
        return None;
    }
    Some(LazyRegistryLookup {
        member_dir: member_dir.to_string(),
        workspace_root,
        runtime_packages: runtime_packages.into_iter().collect(),
        dev_packages: dev_packages.into_iter().collect(),
        build_packages: build_packages.into_iter().collect(),
        registry,
        resolved: OnceLock::new(),
    })
}

fn collect_sections(
    member: &toml::Table,
    member_dir: &str,
    workspace: Option<&Workspace>,
    packages: &mut PackageNames,
) -> [DependencySection; 3] {
    let mut sections: [DependencySection; 3] = Default::default();
    let tables = std::iter::once(member).chain(manifest::target_sections(member));
    for table in tables {
        for (index, name) in DEPENDENCY_SECTIONS.iter().enumerate() {
            sections[index].extend(manifest::section(table, name), member_dir, workspace, packages);
        }
    }
    sections
}

pub(super) fn load_deps(
    member: &toml::Table,
    member_dir: &str,
    workspace_root: String,
    workspace: Option<&Workspace>,
    packages: &mut PackageNames,
    registry: Arc<RegistryState>,
) -> Arc<CargoDeps> {
    let [runtime, dev, build] = collect_sections(member, member_dir, workspace, packages);
    let unlisted_workspace = unlisted_workspace(&runtime, workspace);
    let registry_lookup = build_registry_lookup(
        member_dir,
        workspace_root,
        runtime.registry_packages,
        dev.registry_packages,
        build.registry_packages,
        registry,
    );
    Arc::new(CargoDeps {
        own_crates: manifest::own_crate_names(member),
        runtime: runtime.names,
        dev: dev.names,
        build: build.names,
        unlisted_workspace,
        registry_lookup,
    })
}
