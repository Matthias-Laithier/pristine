use super::*;
use crate::project::repository::loading::load_project;
use crate::project::tests_support::{TempProject, severity_messages as messages};
use crate::reports::findings::Severity;

#[test]
fn javascript_lockfile_paths_and_conflicts_are_classified() {
    assert!(is_test_path("tests/fixtures/sample/package-lock.json"));
    assert!(is_test_path("src/app.test.ts"));
    assert!(is_test_path("web/__tests__/x.ts"));
    assert!(!is_test_path("apps/web/package-lock.json"));
    for (lockfiles, expected) in [
        (
            ["package-lock.json", "pnpm-lock.yaml"],
            "package-lock.json, pnpm-lock.yaml",
        ),
        (["npm-shrinkwrap.json", "yarn.lock"], "npm-shrinkwrap.json, yarn.lock"),
        (["yarn.lock", "bun.lock"], "bun.lock, yarn.lock"),
        (["bun.lock", "bun.lockb"], "bun.lock, bun.lockb"),
    ] {
        let project = TempProject::with_files(&[("package.json", "{\"engines\":{\"node\":\"22\"}}")]);
        for name in lockfiles {
            project.write(name, "");
        }
        assert_eq!(
            messages(&project, check_lockfiles),
            vec![(
                Severity::Error,
                format!("conflicting JavaScript lockfiles ({expected}); keep a single package manager lockfile")
            )]
        );
    }
}
#[test]
fn distinct_directories_and_test_fixtures_do_not_conflict() {
    let project = TempProject::with_files(&[
        ("pnpm-lock.yaml", ""),
        ("apps/web/package-lock.json", ""),
        ("tests/fixtures/sample/package-lock.json", ""),
        ("tests/fixtures/sample/yarn.lock", ""),
    ]);
    assert!(messages(&project, check_lockfiles).is_empty());
}
#[test]
fn cargo_lockfiles_are_expected_for_binaries() {
    let library = TempProject::new();
    library.write(
        "Cargo.toml",
        "[package]\nname = \"library\"\n[lib]\npath = \"src/lib.rs\"\n",
    );
    library.write("src/lib.rs", "");
    let loaded = load_project(&library.path());
    assert!(!cargo_lockfile_expected(&loaded));
    for (manifest, source) in [
        (
            "[package]\nname = \"app\"\n[[bin]]\nname = \"app\"\npath = \"src/main.rs\"\n",
            "",
        ),
        ("[package]\nname = \"app\"\n", "fn main() {}\n"),
        ("[package]\nname = \"app\"\n", ""),
    ] {
        let binary = TempProject::new();
        binary.write("Cargo.toml", manifest);
        if !source.is_empty() {
            binary.write("src/main.rs", source);
        }
        let loaded = load_project(&binary.path());
        assert!(cargo_lockfile_expected(&loaded));
    }
}
#[test]
fn cargo_lockfiles_are_expected_for_binary_workspaces() {
    let workspace = TempProject::with_files(&[
        ("Cargo.toml", "[workspace]\nmembers = [\"crates/app\"]\n"),
        ("crates/app/Cargo.toml", "[package]\nname = \"app\"\n"),
        ("crates/app/src/main.rs", "fn main() {}\n"),
    ]);
    let loaded = load_project(&workspace.path());
    assert!(cargo_lockfile_expected(&loaded));
}
#[test]
fn cargo_container_verification_depends_on_binary_presence() {
    let project = TempProject::with_files(&[("Dockerfile", "FROM rust\n")]);
    project.write(
        "Cargo.toml",
        "[package]\nname = \"library\"\n[lib]\npath = \"src/lib.rs\"\n",
    );
    project.write("src/lib.rs", "");
    assert!(messages(&project, check_lockfiles).is_empty());
    let project = TempProject::with_files(&[
        ("Dockerfile", "FROM rust\n"),
        ("Cargo.toml", "[package]\nname = \"app\"\n"),
        ("src/main.rs", "fn main() {}\n"),
    ]);
    let findings = messages(&project, check_lockfiles);
    assert_eq!(findings.len(), 1);
    assert!(findings[0].1.contains("cannot verify that the lockfile is committed"));
}
#[test]
fn cold_verification_when_git_is_unavailable() {
    let project = TempProject::with_files(&[
        ("Dockerfile", "FROM python\n"),
        ("package.json", "{\"engines\":{\"node\":\"22\"}}"),
    ]);
    let loaded = load_project(&project.path());
    let tracked = tracked_files(&loaded.root);
    assert!(tracked.is_none(), "temporary directories are not git repositories");
}
