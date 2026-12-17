//! PROJ-4: lockfile presence and conflicts.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::FxHashSet;

use crate::project::repository::loading::Project;
use crate::project::repository::paths::{basename, dirname};
use crate::reports::findings::{Finding, Severity};

pub const CHECK_ID: &str = "PROJ-4";
const MIN_CONFLICTING_LOCKFILES: usize = 2;
const JS_LOCKFILES: &[&str] = &[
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
];

const TEST_SUPPORT_FOLDERS: &[&str] = &["__mocks__", "testdata", "fixtures", "__fixtures__", "__snapshots__"];

static TEST_FILE_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:test_.+\.py|.+_test\.(?:py|[cm]?[jt]sx?)|.+\.(?:test|spec|cy)\.[cm]?[jt]sx?)$")
        .expect("valid regex")
});
static TEST_FOLDER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:(?:.+[-_.])?(?:tests?|e2e)|testing|specs?|__tests__|cypress)$").expect("valid regex")
});

fn holds_test_material(name: &str) -> bool {
    TEST_FOLDER.is_match(&name.to_lowercase()) || TEST_SUPPORT_FOLDERS.contains(&name.to_lowercase().as_str())
}

fn is_test_path(path: &str) -> bool {
    let parts: Vec<&str> = path.split('/').collect();
    let name = parts.last().copied().unwrap_or(path);
    let in_test_material = parts[..parts.len().saturating_sub(1)]
        .iter()
        .any(|part| holds_test_material(part));
    in_test_material
        || TEST_FILE_NAME.is_match(name)
        || parts[..parts.len().saturating_sub(1)].contains(&"__tests__")
        || name == "conftest.py"
}

fn tracked_files(root: &Path) -> Option<FxHashSet<String>> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["ls-files", "--cached", "-z"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    Some(
        text.split('\0')
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .collect(),
    )
}

fn uncommitted_lockfiles(project: &Project) -> Vec<Finding> {
    let container_files = project.container_build_files();
    let manifests: Vec<&str> = LOCKFILES
        .iter()
        .map(|(manifest, _)| *manifest)
        .filter(|manifest| project.entries.contains(*manifest))
        .collect();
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
        .filter_map(|manifest| {
            let names = LOCKFILES
                .iter()
                .find(|(known, _)| known == manifest)
                .map(|(_, names)| *names)
                .unwrap_or(&[]);
            if names.iter().any(|name| tracked.contains(*name)) {
                return None;
            }
            let joined = names.join(", ");
            Some(Finding::code(
                project.shown(manifest),
                1,
                CHECK_ID,
                Severity::Warning,
                format!(
                    "deployable application (container build file {container}) has no committed lockfile for {manifest}; commit one of {joined}"
                ),
            ))
        })
        .collect()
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
        .filter(|(_, paths)| paths.len() >= MIN_CONFLICTING_LOCKFILES)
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

pub const CHECKS: &[fn(&Project) -> Vec<Finding>] = &[uncommitted_lockfiles, conflicting_lockfiles];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::repository::loading::load_project;
    use crate::project::tests_support::TempProject;

    fn messages(project: &TempProject) -> Vec<(Severity, String)> {
        let loaded = load_project(&project.path());
        CHECKS
            .iter()
            .flat_map(|check| check(&loaded))
            .map(|finding| (finding.severity, finding.message))
            .collect()
    }

    #[test]
    fn test_paths_cover_folders_and_names() {
        assert!(is_test_path("tests/fixtures/sample/package-lock.json"));
        assert!(is_test_path("src/app.test.ts"));
        assert!(is_test_path("web/__tests__/x.ts"));
        assert!(!is_test_path("apps/web/package-lock.json"));
    }

    #[test]
    fn conflicting_root_lockfiles_are_errors() {
        for (lockfiles, expected) in [
            (
                ["package-lock.json", "pnpm-lock.yaml"],
                "package-lock.json, pnpm-lock.yaml",
            ),
            (["npm-shrinkwrap.json", "yarn.lock"], "npm-shrinkwrap.json, yarn.lock"),
            (["yarn.lock", "bun.lock"], "bun.lock, yarn.lock"),
            (["bun.lock", "bun.lockb"], "bun.lock, bun.lockb"),
        ] {
            let project = TempProject::new();
            project.write("package.json", "{\"engines\":{\"node\":\"22\"}}");
            for name in lockfiles {
                project.write(name, "");
            }
            assert_eq!(
                messages(&project),
                vec![(
                    Severity::Error,
                    format!("conflicting JavaScript lockfiles ({expected}); keep a single package manager lockfile")
                )]
            );
        }
    }

    #[test]
    fn distinct_directories_and_test_fixtures_do_not_conflict() {
        let project = TempProject::new();
        project.write("pnpm-lock.yaml", "");
        project.write("apps/web/package-lock.json", "");
        project.write("tests/fixtures/sample/package-lock.json", "");
        project.write("tests/fixtures/sample/yarn.lock", "");
        assert!(messages(&project).is_empty());
    }

    #[test]
    fn cold_verification_when_git_is_unavailable() {
        // A non-git directory still lets the check run; git exists on the host but not in this tree.
        let project = TempProject::new();
        project.write("Dockerfile", "FROM python\n");
        project.write("package.json", "{\"engines\":{\"node\":\"22\"}}");
        let loaded = load_project(&project.path());
        let tracked = tracked_files(&loaded.root);
        assert!(tracked.is_none(), "temporary directories are not git repositories");
    }
}
