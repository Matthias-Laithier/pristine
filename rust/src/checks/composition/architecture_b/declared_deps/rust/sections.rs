use std::sync::Arc;

use rustc_hash::FxHashSet;

use super::CargoDeps;
use super::manifest::{self, PackageNames, Workspace};
use crate::imports::paths::join;

const DEPENDENCY_SECTIONS: &[&str] = &["dependencies", "dev-dependencies", "build-dependencies"];

#[derive(Debug, Default)]
struct DependencySection {
    names: FxHashSet<String>,
    inherited: FxHashSet<String>,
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
            self.names
                .insert(dependency_extern_name(key, value, member_dir, workspace, packages));
        }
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

fn dependency_extern_name(
    key: &str,
    value: &toml::Value,
    member_dir: &str,
    workspace: Option<&Workspace>,
    packages: &mut PackageNames,
) -> String {
    let (base, value) = dependency_value(key, value, member_dir, workspace);
    let path = value
        .as_table()
        .and_then(|entry| entry.get("path"))
        .and_then(toml::Value::as_str);
    path.and_then(|path| manifest::package_extern_name(&join(base, path), packages))
        .unwrap_or_else(|| manifest::crate_name(key))
}

pub(super) fn find_cargo_deps(directory: &str, current: &str) -> Option<Arc<CargoDeps>> {
    let (member_dir, member) = manifest::member_at(directory, current)?;
    let workspace = manifest::find_workspace(&member_dir, &member);
    let mut packages = PackageNames::default();
    Some(load_deps(&member, &member_dir, workspace.as_ref(), &mut packages))
}

fn load_deps(
    member: &toml::Table,
    member_dir: &str,
    workspace: Option<&Workspace>,
    packages: &mut PackageNames,
) -> Arc<CargoDeps> {
    let mut sections: [DependencySection; 3] = Default::default();
    let tables = std::iter::once(member).chain(manifest::target_sections(member));
    for table in tables {
        for (index, name) in DEPENDENCY_SECTIONS.iter().enumerate() {
            sections[index].extend(manifest::section(table, name), member_dir, workspace, packages);
        }
    }
    let [runtime, dev, build] = sections;
    let unlisted_workspace = workspace.map_or_else(FxHashSet::default, |workspace| {
        runtime.inherited.difference(&workspace.names).cloned().collect()
    });
    Arc::new(CargoDeps {
        own_crates: manifest::own_crate_names(member),
        runtime: runtime.names,
        dev: dev.names,
        build: build.names,
        unlisted_workspace,
    })
}
