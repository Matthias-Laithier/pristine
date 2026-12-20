use std::path::Path;
use std::sync::Arc;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::imports::paths::{dirname, join};

const MANIFEST: &str = "Cargo.toml";
pub(super) type PackageNames = FxHashMap<String, Option<String>>;
pub(super) type WorkspaceCache = FxHashMap<String, Option<Arc<Workspace>>>;

pub(super) struct Workspace {
    root: String,
    manifest: toml::Table,
    pub(super) names: FxHashSet<String>,
}

impl Workspace {
    pub(super) fn new(root: String, manifest: toml::Table) -> Self {
        let names = workspace_dependency_names(&manifest);
        Self { root, manifest, names }
    }

    pub(super) fn dependency(&self, key: &str) -> Option<(&str, &toml::Value)> {
        let workspace = workspace_table(&self.manifest)?;
        let value = section(workspace, "dependencies")?.get(key)?;
        Some((&self.root, value))
    }

    pub(super) fn root(&self) -> &str {
        &self.root
    }
}

pub(super) fn manifest_at(directory: &str) -> Result<Option<toml::Table>, ()> {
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

pub(super) fn lib_extern_name(table: &toml::Table) -> Option<String> {
    section(table, "lib")?.get("name")?.as_str().map(crate_name)
}

fn extern_name(table: &toml::Table) -> Option<String> {
    let package = section(table, "package").and_then(|section| section.get("name"));
    lib_extern_name(table).or_else(|| package.and_then(toml::Value::as_str).map(crate_name))
}

pub(super) fn package_extern_name(directory: &str, packages: &mut PackageNames) -> Option<String> {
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

pub(super) fn crate_name(raw: &str) -> String {
    raw.trim().replace('-', "_")
}

pub(super) fn section<'a>(table: &'a toml::Table, name: &str) -> Option<&'a toml::Table> {
    table.get(name).and_then(toml::Value::as_table)
}

pub(super) fn inherits_workspace(value: &toml::Value) -> bool {
    value
        .as_table()
        .and_then(|entry| entry.get("workspace"))
        .and_then(toml::Value::as_bool)
        .is_some_and(|inherited| inherited)
}

pub(super) fn target_sections(member: &toml::Table) -> Vec<&toml::Table> {
    member
        .get("target")
        .and_then(toml::Value::as_table)
        .map(|targets| targets.values().filter_map(toml::Value::as_table).collect())
        .unwrap_or_default()
}

pub(super) fn own_crate_names(member: &toml::Table) -> FxHashSet<String> {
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

fn workspace_table(table: &toml::Table) -> Option<&toml::Table> {
    table.get("workspace").and_then(toml::Value::as_table)
}

fn workspace_dependency_names(table: &toml::Table) -> FxHashSet<String> {
    workspace_table(table)
        .and_then(|workspace| section(workspace, "dependencies"))
        .map(|table| table.keys().map(|key| crate_name(key)).collect())
        .unwrap_or_default()
}

pub(super) fn parent_directory(cursor: &mut String) -> bool {
    let parent = dirname(cursor).to_string();
    if parent == *cursor || Path::new(&join(cursor, ".git")).exists() {
        return false;
    }
    *cursor = parent;
    true
}

pub(super) fn nearest_manifest_dir_cached(
    directory: &str,
    current: &str,
    cache: &mut FxHashMap<String, Option<String>>,
) -> Option<String> {
    let mut cursor = if directory.is_empty() {
        current.to_string()
    } else {
        join(current, directory)
    };
    let mut visited = Vec::new();
    let found = loop {
        if let Some(cached) = cache.get(&cursor) {
            break cached.clone();
        }
        visited.push(cursor.clone());
        if Path::new(&join(&cursor, MANIFEST)).is_file() {
            break Some(cursor);
        }
        if !parent_directory(&mut cursor) {
            break None;
        }
    };
    for dir in visited {
        cache.insert(dir, found.clone());
    }
    found
}

pub(super) fn member_in_manifest_dir(manifest_dir: &str) -> Option<(String, toml::Table)> {
    match manifest_at(manifest_dir) {
        Ok(Some(table)) if table.contains_key("package") => Some((manifest_dir.to_string(), table)),
        _ => None,
    }
}

fn workspace_at_cached(start: &str, cache: &mut WorkspaceCache) -> Option<Arc<Workspace>> {
    let mut cursor = start.to_string();
    let mut visited = Vec::new();
    let found = loop {
        if let Some(cached) = cache.get(&cursor) {
            break cached.clone();
        }
        visited.push(cursor.clone());
        let Ok(table) = manifest_at(&cursor) else {
            break None;
        };
        if let Some(table) = table
            && workspace_table(&table).is_some()
        {
            break Some(Arc::new(Workspace::new(cursor, table)));
        }
        if !parent_directory(&mut cursor) {
            break None;
        }
    };
    for dir in visited {
        cache.insert(dir, found.clone());
    }
    found
}

pub(super) fn find_workspace_cached(
    member_dir: &str,
    member: &toml::Table,
    cache: &mut WorkspaceCache,
) -> Option<Arc<Workspace>> {
    if workspace_table(member).is_some() {
        return Some(Arc::new(Workspace::new(member_dir.to_string(), member.clone())));
    }
    workspace_at_cached(dirname(member_dir), cache)
}
