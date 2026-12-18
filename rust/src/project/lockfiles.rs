use std::collections::BTreeMap;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::FxHashSet;

use crate::files::path_roles::holds_test_material;
use crate::project::repository::loading::Project;
use crate::project::repository::manifests::{Manifest, array, table};
use crate::project::repository::paths::{basename, dirname, git_stdout, join};
use crate::project::repository::tools::Ecosystem;
use crate::reports::findings::{Finding, Severity};

pub const CHECK_ID: &str = "PROJ-4";
pub(super) const JS_LOCKFILES: &[&str] = &[
    "package-lock.json",
    "npm-shrinkwrap.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "bun.lock",
    "bun.lockb",
];
const LOCKFILES: &[(&str, &[&str])] = &[
    ("pyproject.toml", &["uv.lock", "poetry.lock", "pdm.lock", "pylock.toml"]),
    ("package.json", JS_LOCKFILES),
    ("Cargo.toml", &["Cargo.lock"]),
];
pub const CHECKS: &[fn(&Project) -> Vec<Finding>] = &[uncommitted_lockfiles, conflicting_lockfiles];
static TEST_FILE_NAME: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"^(?:test_.+\.py|.+_test\.(?:py|[cm]?[jt]sx?)|.+\.(?:test|spec|cy)\.[cm]?[jt]sx?)$").ok()
});
pub(crate) fn is_test_path(path: &str) -> bool {
    let parts: Vec<&str> = path.split('/').collect();
    let name = parts.last().copied().unwrap_or(path);
    let parents = &parts[..parts.len().saturating_sub(1)];
    parents.iter().any(|part| holds_test_material(part))
        || TEST_FILE_NAME.as_ref().is_some_and(|regex| regex.is_match(name))
        || parents.contains(&"__tests__")
        || name == "conftest.py"
}
fn js_lockfiles_by_directory(project: &Project) -> BTreeMap<String, Vec<String>> {
    let mut discovered: Vec<String> = project
        .files
        .iter()
        .filter(|path| JS_LOCKFILES.contains(&basename(path)))
        .filter(|path| !is_test_path(path))
        .cloned()
        .collect();
    for entry in &project.entries {
        if JS_LOCKFILES.contains(&entry.as_str()) && project.reader.is_local_file(entry) {
            discovered.push(entry.clone());
        }
    }
    discovered.sort();
    discovered.dedup();
    let mut by_directory: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for path in discovered {
        let directory = dirname(&path);
        let key = if directory.is_empty() { "." } else { directory };
        by_directory.entry(key.to_string()).or_default().push(path);
    }
    by_directory
}
fn conflicting_lockfiles(project: &Project) -> Vec<Finding> {
    js_lockfiles_by_directory(project)
        .into_iter()
        .filter(|(_, paths)| paths.len() >= 2)
        .map(|(_, paths)| {
            let joined = paths.join(", ");
            Finding::code(
                project.shown(&paths[0]),
                1,
                CHECK_ID,
                Severity::Error,
                format!("conflicting JavaScript lockfiles ({joined}); keep a single package manager lockfile"),
            )
        })
        .collect()
}
fn cargo_auto_bin(path: &str, directory: &str) -> bool {
    let prefix = join(directory, "src/bin/");
    let Some(relative) = path.strip_prefix(prefix.as_str()) else {
        return false;
    };
    (relative.ends_with(".rs") && !relative.contains('/')) || relative.ends_with("/main.rs")
}
fn cargo_manifest_has_binary(project: &Project, manifest: &Manifest) -> bool {
    let document = &manifest.settings;
    if !array(document, "bin").is_empty() {
        return true;
    }
    let package = table(document, "package");
    if package.is_empty() || package.get("autobins").and_then(|value| value.as_bool()) == Some(false) {
        return false;
    }
    let directory = dirname(&manifest.path);
    let main = join(directory, "src/main.rs");
    if project.files.contains(&main) || project.files.iter().any(|path| cargo_auto_bin(path, directory)) {
        return true;
    }
    !document.contains_key("lib") && !project.files.contains(&join(directory, "src/lib.rs"))
}
pub(crate) fn cargo_lockfile_expected(project: &Project) -> bool {
    if project.reader.is_local_file("Cargo.lock") {
        return true;
    }
    let manifests = project.manifests(Ecosystem::Rust);
    let Some(root) = project.root_manifest(Ecosystem::Rust) else {
        return project.entries.contains("Cargo.toml")
            || manifests
                .iter()
                .any(|manifest| cargo_manifest_has_binary(project, manifest));
    };
    if cargo_manifest_has_binary(project, root) {
        return true;
    }
    !table(&root.settings, "workspace").is_empty()
        && manifests
            .iter()
            .any(|manifest| cargo_manifest_has_binary(project, manifest))
}
pub(crate) fn tracked_files(root: &Path) -> Option<FxHashSet<String>> {
    let text = git_stdout(root, &["ls-files", "--cached", "-z"])?;
    Some(
        text.split('\0')
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .collect(),
    )
}
fn deployable_manifests(project: &Project) -> Vec<&'static str> {
    LOCKFILES
        .iter()
        .map(|(manifest, _)| *manifest)
        .filter(|manifest| project.entries.contains(*manifest))
        .filter(|manifest| *manifest != "Cargo.toml" || cargo_lockfile_expected(project))
        .collect()
}
fn missing_lockfile(
    project: &Project,
    manifest: &str,
    container: &str,
    tracked: &FxHashSet<String>,
) -> Option<Finding> {
    let names: &[&str] = LOCKFILES
        .iter()
        .find(|(known, _)| *known == manifest)
        .map_or(&[], |(_, names)| *names);
    if names.iter().any(|name| tracked.contains(*name)) {
        return None;
    }
    Some(Finding::code(
        project.shown(manifest),
        1,
        CHECK_ID,
        Severity::Warning,
        format!(
            "deployable application (container build file {container}) has no committed lockfile for {manifest}; commit one of {}",
            names.join(", ")
        ),
    ))
}
pub(super) fn uncommitted_lockfiles(project: &Project) -> Vec<Finding> {
    let container_files = project.container_build_files();
    let manifests = deployable_manifests(project);
    let Some(container) = container_files.first() else {
        return Vec::new();
    };
    if manifests.is_empty() {
        return Vec::new();
    }
    let Some(tracked) = tracked_files(&project.root) else {
        return vec![Finding::verification(
            project.shown(manifests[0]),
            1,
            CHECK_ID,
            Severity::Warning,
            "cannot verify that the lockfile is committed: 'git ls-files' failed, so this is not a readable git repository",
        )];
    };
    manifests
        .iter()
        .filter_map(|manifest| missing_lockfile(project, manifest, container, &tracked))
        .collect()
}
#[cfg(test)]
mod tests {
    include!("tests/lockfiles.rs");
}
