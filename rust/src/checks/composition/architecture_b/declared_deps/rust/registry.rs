use std::path::{Path, PathBuf};

use rustc_hash::FxHashMap;

use super::manifest;

const KNOWN_LIB_NAMES: &[(&str, &str)] = &[
    ("libcst", "libcst_native"),
    ("rust-crypto", "crypto"),
    ("rust-argon2", "argon2"),
];

type LockedVersions = FxHashMap<String, Vec<String>>;

pub(super) struct Registry {
    locked: LockedVersions,
    cargo_home: Option<PathBuf>,
}

pub(super) fn cargo_home() -> Option<PathBuf> {
    std::env::var_os("CARGO_HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|home| !home.is_empty())
                .map(|home| PathBuf::from(home).join(".cargo"))
        })
}

pub(super) fn load(member_dir: &str, workspace_root: &str, cargo_home: Option<&Path>) -> Registry {
    Registry {
        locked: locked_versions(member_dir, workspace_root),
        cargo_home: cargo_home.map(Path::to_path_buf),
    }
}

impl Registry {
    pub(super) fn names(&self, key: &str, value: &toml::Value) -> Vec<String> {
        if !is_registry_dependency(value) {
            return Vec::new();
        }
        let package = package_name(key, value);
        let mut names: Vec<String> = known_lib_name(package).into_iter().collect();
        if let Some(versions) = self.locked.get(package) {
            names.extend(
                versions
                    .iter()
                    .filter_map(|version| self.cached_lib_name(package, version)),
            );
        }
        names
    }

    fn cached_lib_name(&self, package: &str, version: &str) -> Option<String> {
        let source = self.cargo_home.as_ref()?.join("registry").join("src");
        std::fs::read_dir(source)
            .ok()?
            .filter_map(Result::ok)
            .find_map(|entry| cached_manifest_name(&entry.path(), package, version))
    }
}

fn is_registry_dependency(value: &toml::Value) -> bool {
    value.as_table().is_none_or(|table| {
        !table.contains_key("path") && !table.contains_key("git") && !table.contains_key("workspace")
    })
}

fn package_name<'a>(key: &'a str, value: &'a toml::Value) -> &'a str {
    value
        .as_table()
        .and_then(|table| table.get("package"))
        .and_then(toml::Value::as_str)
        .unwrap_or(key)
}

fn known_lib_name(package: &str) -> Option<String> {
    KNOWN_LIB_NAMES
        .iter()
        .find(|(name, _)| *name == package)
        .map(|(_, name)| manifest::crate_name(name))
}

fn cached_manifest_name(registry: &Path, package: &str, version: &str) -> Option<String> {
    let directory = registry.join(format!("{package}-{version}"));
    manifest::manifest_at(&directory.to_string_lossy())
        .ok()
        .flatten()
        .and_then(|table| manifest::lib_extern_name(&table))
}

fn lockfile(member_dir: &str, workspace_root: &str) -> Option<PathBuf> {
    let root = Path::new(workspace_root);
    let mut directory = Path::new(member_dir);
    loop {
        let candidate = directory.join("Cargo.lock");
        if candidate.is_file() {
            return Some(candidate);
        }
        if directory == root || !directory.starts_with(root) {
            return None;
        }
        directory = directory.parent()?;
    }
}

fn locked_versions(member_dir: &str, workspace_root: &str) -> LockedVersions {
    let Some(path) = lockfile(member_dir, workspace_root) else {
        return LockedVersions::default();
    };
    let Ok(text) = std::fs::read_to_string(path) else {
        return LockedVersions::default();
    };
    let Ok(toml::Value::Table(table)) = text.parse::<toml::Value>() else {
        return LockedVersions::default();
    };
    package_versions(&table)
}

fn package_versions(table: &toml::Table) -> LockedVersions {
    let mut versions = LockedVersions::default();
    let packages = table.get("package").and_then(toml::Value::as_array);
    for package in packages.into_iter().flatten().filter_map(toml::Value::as_table) {
        if let Some((name, version)) = lock_package(package) {
            versions.entry(name.to_string()).or_default().push(version.to_string());
        }
    }
    versions
}

fn lock_package(package: &toml::Table) -> Option<(&str, &str)> {
    Some((package.get("name")?.as_str()?, package.get("version")?.as_str()?))
}
