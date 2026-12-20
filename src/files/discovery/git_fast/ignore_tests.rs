use std::path::Path;

use crate::files::git::{UNIGNORED_FILES, ls_files};
use crate::files::test_support::TempDir;

use super::context::is_ignored_dir;
use super::fast_git_files;

fn has_ignored_ancestor(name: &str) -> bool {
    name.rsplit_once('/')
        .is_some_and(|(parent, _)| parent.split('/').any(is_ignored_dir))
}

fn git_expected_files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = ls_files(dir, &UNIGNORED_FILES)
        .expect("git ls-files")
        .into_iter()
        .filter(|name| !has_ignored_ancestor(name) && dir.join(name).is_file())
        .collect();
    names.sort_unstable();
    names
}

fn fast_sorted_names(dir: &Path) -> Option<Vec<String>> {
    let mut names: Vec<String> = fast_git_files(dir)?.into_iter().map(|entry| entry.name).collect();
    names.sort_unstable();
    Some(names)
}

fn seed_files(temp: &TempDir, names: &[&str]) {
    for name in names {
        temp.write(name, "x = 1\n");
    }
}

fn assert_membership(names: &[String], included: &[&str], excluded: &[&str]) {
    for name in included {
        assert!(names.iter().any(|item| item == name), "expected {name}");
    }
    for name in excluded {
        assert!(!names.iter().any(|item| item == name), "unexpected {name}");
    }
}

#[test]
fn fast_path_matches_git_for_safe_ascii_character_classes() {
    let Some(temp) = TempDir::repository("fast-git-charclass") else {
        return;
    };
    temp.write(".gitignore", "*.py[cod]\nreport.[0-9]*.json\n");
    seed_files(
        &temp,
        &[
            "app.py",
            "app.pyc",
            "app.pyo",
            "app.pyd",
            "app.pyz",
            "sub/mod.pyc",
            "sub/mod.py",
            "report.0.json",
            "report.9a.json",
            "report.x.json",
        ],
    );
    let expected = git_expected_files(temp.path());
    assert_eq!(fast_sorted_names(temp.path()), Some(expected.clone()));
    assert_membership(
        &expected,
        &["app.py", "app.pyz", "report.x.json"],
        &["app.pyc", "app.pyo", "app.pyd", "report.0.json"],
    );
}

#[test]
fn fast_path_matches_git_for_ordered_negation_rules() {
    let Some(temp) = TempDir::repository("fast-git-negation") else {
        return;
    };
    temp.write(
        ".gitignore",
        "*.log\n!keep.log\n!reignored.log\nreignored.log\nbuild/\n!build/\nsecret/\n!secret/hidden.py\npartial/*\n!partial/ok.py\n*.tmp\n!onlydir/\n",
    );
    seed_files(
        &temp,
        &[
            "drop.log",
            "keep.log",
            "reignored.log",
            "build/a.py",
            "secret/hidden.py",
            "partial/drop.py",
            "partial/ok.py",
            "onlydir",
            "onlydir.tmp",
        ],
    );
    let expected = git_expected_files(temp.path());
    assert_eq!(fast_sorted_names(temp.path()), Some(expected.clone()));
    assert_membership(
        &expected,
        &["keep.log", "build/a.py", "partial/ok.py"],
        &["drop.log", "reignored.log", "secret/hidden.py", "partial/drop.py"],
    );
}

#[test]
fn fast_path_matches_git_for_nested_gitignore_negation_precedence() {
    let Some(temp) = TempDir::repository("fast-git-nested-neg") else {
        return;
    };
    temp.write(".gitignore", "*.log\n!override.log\nfoo/\n");
    temp.write("sub/.gitignore", "!local.log\noverride.log\n!/deep/**/*\n");
    seed_files(
        &temp,
        &[
            "root.log",
            "override.log",
            "sub/drop.log",
            "sub/local.log",
            "sub/override.log",
            "sub/deep/foo/bar.py",
            "sub/other/foo/bar.py",
        ],
    );
    assert_eq!(fast_sorted_names(temp.path()), Some(git_expected_files(temp.path())));
    assert_eq!(
        fast_sorted_names(&temp.path().join("sub")),
        Some(git_expected_files(&temp.path().join("sub")))
    );
}
