use std::path::Path;
use std::sync::Arc;

use rustc_hash::{FxHashMap, FxHashSet};

use super::CargoDeps;
use crate::imports::paths::{dirname, join};

const DEPENDENCY_SECTIONS: &[&str] = &["dependencies", "dev-dependencies", "build-dependencies"];
const MANIFEST: &str = "Cargo.toml";
type PackageNames = FxHashMap<String, Option<String>>;

#[derive(Debug, Default)]
struct DependencySection {
    names: FxHashSet<String>,
    inherited: FxHashSet<String>,
}

impl DependencySection {
    fn extend(&mut self, table: Option<&toml::Table>, member_dir: &str, packages: &mut PackageNames) {
        let Some(table) = table else {
            return;
        };
        for (key, value) in table {
            if inherits_workspace(value) {
                self.inherited.insert(crate_name(key));
            }
            self.names
                .insert(dependency_extern_name(key, value, member_dir, packages));
        }
    }
}

fn manifest_at(directory: &str) -> Result<Option<toml::Table>, ()> {
    let path = join(directory, MANIFEST);
    if !Path::new(&path).is_file() {
        return Ok(None);
    }
    let text = std::fs::read_to_string(&path).map_err(|_| ())?;
    match text.parse::<toml::Value>() {
        Ok(toml::Value::Table(table)) => Ok(Some(table)),
        _ => Err(()),
    }
}

fn extern_name(table: &toml::Table) -> Option<String> {
    let name = |key| section(table, key).and_then(|section| section.get("name"));
    name("lib")
        .or_else(|| name("package"))
        .and_then(toml::Value::as_str)
        .map(crate_name)
}

fn package_extern_name(directory: &str, packages: &mut PackageNames) -> Option<String> {
    packages
        .entry(directory.to_string())
        .or_insert_with(|| {
            manifest_at(directory)
                .ok()
                .flatten()
                .and_then(|table| extern_name(&table))
        })
        .clone()
}

fn crate_name(raw: &str) -> String {
    raw.trim().replace('-', "_")
}
fn dependency_extern_name(key: &str, value: &toml::Value, member_dir: &str, packages: &mut PackageNames) -> String {
    let path = value
        .as_table()
        .and_then(|entry| entry.get("path"))
        .and_then(toml::Value::as_str);
    path.and_then(|path| package_extern_name(&join(member_dir, path), packages))
        .unwrap_or_else(|| crate_name(key))
}

fn section<'a>(table: &'a toml::Table, name: &str) -> Option<&'a toml::Table> {
    table.get(name).and_then(toml::Value::as_table)
}

fn inherits_workspace(value: &toml::Value) -> bool {
    value
        .as_table()
        .and_then(|entry| entry.get("workspace"))
        .and_then(toml::Value::as_bool)
        .is_some_and(|inherited| inherited)
}

fn target_sections(member: &toml::Table) -> Vec<&toml::Table> {
    member
        .get("target")
        .and_then(toml::Value::as_table)
        .map(|targets| targets.values().filter_map(toml::Value::as_table).collect())
        .unwrap_or_default()
}

fn own_crate_names(member: &toml::Table) -> FxHashSet<String> {
    let package = member.get("package").and_then(toml::Value::as_table);
    let libraries = match member.get("lib") {
        Some(toml::Value::Table(lib)) => vec![lib],
        Some(toml::Value::Array(targets)) => targets.iter().filter_map(toml::Value::as_table).collect(),
        _ => Vec::new(),
    };
    package
        .into_iter()
        .chain(libraries)
        .filter_map(|table| table.get("name").and_then(toml::Value::as_str))
        .map(crate_name)
        .collect()
}

fn workspace_dependency_names(workspace: &toml::Table) -> FxHashSet<String> {
    section(workspace, "dependencies")
        .map(|table| table.keys().map(|key| crate_name(key)).collect())
        .unwrap_or_default()
}

fn workspace_dependencies(table: &toml::Table) -> Option<FxHashSet<String>> {
    table
        .get("workspace")
        .and_then(toml::Value::as_table)
        .map(workspace_dependency_names)
}

fn parent_directory(cursor: &mut String) -> bool {
    let parent = dirname(cursor).to_string();
    if parent == *cursor || Path::new(&join(cursor, ".git")).exists() {
        return false;
    }
    *cursor = parent;
    true
}

fn member_at(directory: &str, current: &str) -> Option<(String, toml::Table)> {
    let mut cursor = if directory.is_empty() {
        current.to_string()
    } else {
        join(current, directory)
    };
    loop {
        match manifest_at(&cursor) {
            Ok(Some(table)) if table.contains_key("package") => return Some((cursor, table)),
            Ok(None) => {}
            Ok(Some(_)) | Err(()) => return None,
        }
        if !parent_directory(&mut cursor) {
            return None;
        }
    }
}

fn workspace_names(start: &str) -> Option<FxHashSet<String>> {
    let mut cursor = start.to_string();
    loop {
        let Ok(table) = manifest_at(&cursor) else {
            return None;
        };
        if let Some(names) = table.as_ref().and_then(workspace_dependencies) {
            return Some(names);
        }
        if !parent_directory(&mut cursor) {
            return None;
        }
    }
}

pub(super) fn find_cargo_deps(directory: &str, current: &str) -> Option<Arc<CargoDeps>> {
    let (member_dir, member) = member_at(directory, current)?;
    let workspace = workspace_dependencies(&member).or_else(|| workspace_names(dirname(&member_dir)));
    let mut packages = PackageNames::default();
    Some(load_deps(&member, &member_dir, workspace.as_ref(), &mut packages))
}

fn load_deps(
    member: &toml::Table,
    member_dir: &str,
    workspace: Option<&FxHashSet<String>>,
    packages: &mut PackageNames,
) -> Arc<CargoDeps> {
    let mut sections: [DependencySection; 3] = Default::default();
    let tables = std::iter::once(member).chain(target_sections(member));
    for table in tables {
        for (index, name) in DEPENDENCY_SECTIONS.iter().enumerate() {
            sections[index].extend(section(table, name), member_dir, packages);
        }
    }
    let [runtime, dev, build] = sections;
    let unlisted_workspace = workspace.map_or_else(FxHashSet::default, |declared| {
        runtime.inherited.difference(declared).cloned().collect()
    });
    Arc::new(CargoDeps {
        own_crates: own_crate_names(member),
        runtime: runtime.names,
        dev: dev.names,
        build: build.names,
        unlisted_workspace,
    })
}
