use std::path::{Path, PathBuf};

use rustc_hash::FxHashMap;

pub(super) type LockedVersions = FxHashMap<String, Vec<String>>;

pub(super) fn find_lockfile(member_dir: &str, workspace_root: &str) -> Option<PathBuf> {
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

pub(super) fn parse_lockfile(path: &Path) -> LockedVersions {
    let Ok(text) = std::fs::read_to_string(path) else {
        return LockedVersions::default();
    };
    let Ok(table) = text.parse::<toml::Table>() else {
        return LockedVersions::default();
    };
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
