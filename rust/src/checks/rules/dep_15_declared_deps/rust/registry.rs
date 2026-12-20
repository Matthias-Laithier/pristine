use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use rustc_hash::{FxHashMap, FxHashSet};

use super::lockfile::{LockedVersions, find_lockfile, parse_lockfile};
use super::manifest;

const KNOWN_LIB_NAMES: &[(&str, &str)] = &[
    ("libcst", "libcst_native"),
    ("rust-crypto", "crypto"),
    ("rust-argon2", "argon2"),
];

#[derive(Debug, Default)]
pub(super) struct RegistryState {
    cargo_home: Option<PathBuf>,
    src_dirs: OnceLock<Vec<PathBuf>>,
    lockfiles: Mutex<FxHashMap<PathBuf, Arc<LockedVersions>>>,
    cached_lib_names: Mutex<FxHashMap<(String, String), Option<String>>>,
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

impl RegistryState {
    pub(super) fn new(cargo_home: Option<PathBuf>) -> Self {
        Self {
            cargo_home,
            src_dirs: OnceLock::new(),
            lockfiles: Mutex::new(FxHashMap::default()),
            cached_lib_names: Mutex::new(FxHashMap::default()),
        }
    }

    pub(super) fn resolve_lib_names(
        &self,
        member_dir: &str,
        workspace_root: &str,
        packages: &[String],
    ) -> FxHashSet<String> {
        let mut names = FxHashSet::default();
        if packages.is_empty() {
            return names;
        }
        let src_dirs = self.registry_src_dirs();
        if src_dirs.is_empty() {
            return names;
        }
        let Some(lockfile_path) = find_lockfile(member_dir, workspace_root) else {
            return names;
        };
        let locked = self.locked_versions(&lockfile_path);
        for package in packages {
            self.collect_package_lib_names(src_dirs, &locked, package, &mut names);
        }
        names
    }

    fn collect_package_lib_names(
        &self,
        src_dirs: &[PathBuf],
        locked: &LockedVersions,
        package: &str,
        names: &mut FxHashSet<String>,
    ) {
        let Some(versions) = locked.get(package) else {
            return;
        };
        for version in versions {
            if let Some(lib_name) = self.cached_lib_name(src_dirs, package, version) {
                names.insert(lib_name);
            }
        }
    }

    fn registry_src_dirs(&self) -> &[PathBuf] {
        self.src_dirs.get_or_init(|| {
            let Some(home) = self.cargo_home.as_ref() else {
                return Vec::new();
            };
            let Ok(entries) = std::fs::read_dir(home.join("registry").join("src")) else {
                return Vec::new();
            };
            entries.filter_map(Result::ok).map(|entry| entry.path()).collect()
        })
    }

    fn locked_versions(&self, path: &Path) -> Arc<LockedVersions> {
        if let Ok(guard) = self.lockfiles.lock()
            && let Some(cached) = guard.get(path)
        {
            return Arc::clone(cached);
        }
        let loaded = Arc::new(parse_lockfile(path));
        if let Ok(mut guard) = self.lockfiles.lock() {
            return Arc::clone(guard.entry(path.to_path_buf()).or_insert_with(|| Arc::clone(&loaded)));
        }
        loaded
    }

    fn cached_lib_name(&self, src_dirs: &[PathBuf], package: &str, version: &str) -> Option<String> {
        let key = (package.to_string(), version.to_string());
        if let Ok(guard) = self.cached_lib_names.lock()
            && let Some(cached) = guard.get(&key)
        {
            return cached.clone();
        }
        let found = src_dirs
            .iter()
            .find_map(|registry| cached_manifest_name(registry, package, version));
        if let Ok(mut guard) = self.cached_lib_names.lock() {
            guard.insert(key, found.clone());
        }
        found
    }
}

pub(super) fn registry_package_name<'a>(key: &'a str, value: &'a toml::Value) -> Option<&'a str> {
    let is_registry = value.as_table().is_none_or(|table| {
        !table.contains_key("path") && !table.contains_key("git") && !table.contains_key("workspace")
    });
    is_registry.then(|| {
        value
            .as_table()
            .and_then(|table| table.get("package"))
            .and_then(toml::Value::as_str)
            .unwrap_or(key)
    })
}

pub(super) fn known_lib_name(package: &str) -> Option<String> {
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
