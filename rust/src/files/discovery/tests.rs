use std::collections::BTreeSet;
use std::path::PathBuf;

use crate::files::test_support::{TempDir, commit_all, git, git_available, init_repo, with_current_dir};

use super::*;

fn patterns(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_string()).collect()
}

fn repo_with_commit(label: &str) -> Option<TempDir> {
    if !git_available() {
        return None;
    }
    let temp = TempDir::new(label);
    init_repo(temp.path());
    Some(temp)
}

#[test]
fn missing_paths_and_display_helpers_resolve_from_the_working_directory() {
    let temp = TempDir::new("missing");
    temp.write("present.py", "value = 1\n");
    with_current_dir(temp.path(), || {
        let missing = missing_paths(&[
            PathBuf::from("present.py"),
            PathBuf::from("nope.py"),
            temp.path().join("nested/missing.py"),
        ]);
        assert_eq!(missing, ["nope.py", "nested/missing.py"]);
        assert_eq!(relative_to("/repo/a.py", "/repo"), "a.py");
        assert_eq!(relative_to("/repo", "/repo"), ".");
        assert_eq!(relative_to("/other/a.py", "/repo"), "/other/a.py");
        assert_eq!(display_path(std::path::Path::new("present.py")), "present.py");
        assert_eq!(display_paths(&[PathBuf::from("present.py")]), ["present.py"]);
    });
}

#[test]
fn git_listings_keep_tracked_and_untracked_files_only() {
    let Some(temp) = repo_with_commit("git-discovery") else {
        return;
    };
    temp.write("tracked.py", "tracked = 1\n");
    temp.write("untracked.py", "untracked = 1\n");
    temp.write("ignored.py", "ignored = 1\n");
    temp.write("node_modules/vendored.py", "vendored = 1\n");
    assert!(git(temp.path(), &["add", "tracked.py"]));
    temp.write(".gitignore", "ignored.py\n");
    with_current_dir(temp.path(), || {
        assert_eq!(
            discover_files(&[PathBuf::from(".")], &[]),
            [".gitignore", "tracked.py", "untracked.py"]
        );
        assert_eq!(
            discover_files(&[PathBuf::from(".")], &patterns(&["*.py"])),
            [".gitignore"]
        );
    });
}

#[test]
fn glob_translation_matches_python_output() {
    for (pattern, expected) in [
        ("vendor", r"(?s:vendor)\z"),
        ("vendor/**", r"(?s:vendor/.*)\z"),
        ("*.py", r"(?s:[^/]*\.py)\z"),
        ("src/*/app.py", r"(?s:src/[^/]+/app\.py)\z"),
        ("a/**/b", r"(?s:a/(?:.+/)?b)\z"),
        ("**/*.py", r"(?s:(?:.+/)?[^/]*\.py)\z"),
        ("a[b-d]e", r"(?s:a[b-d]e)\z"),
        ("a[!b]", r"(?s:a[^b])\z"),
        ("a[^b]", r"(?s:a[\^b])\z"),
        ("a[]]", r"(?s:a[]])\z"),
        ("a[b", r"(?s:a\[b)\z"),
        (r"a\*b", r"(?s:a\\[^/]*b)\z"),
        ("a?b", r"(?s:a[^/]b)\z"),
        ("a**b", r"(?s:a[^/]*b)\z"),
        ("a-c-e", r"(?s:a\-c\-e)\z"),
        ("[a&&b]", r"(?s:[a\&\&b])\z"),
        ("[z-a]", r"(?s:[^\s\S])\z"),
        ("my file", r"(?s:my\ file)\z"),
        ("**", r"(?s:.*)\z"),
    ] {
        assert_eq!(glob_translate(pattern), expected, "{pattern}");
    }
}

#[test]
fn exclude_matcher_handles_empty_patterns_and_trailing_slashes() {
    for (path, exclude, expected) in [
        ("src/app.py", &["", "/"][..], false),
        ("dist/bundle.js", &["dist/"][..], true),
        ("vendor/lib.py", &["vendor"][..], true),
        ("vendor/deep/lib.py", &["vendor"][..], true),
        ("vendorx/lib.py", &["vendor"][..], false),
        ("generated/a/b.py", &["generated/**"][..], true),
        ("generated", &["generated/**"][..], false),
        (".hidden/a.py", &["**/*.py"][..], true),
        ("src/a/b.py", &["src/*/app.py"][..], false),
        ("src/a/app.py", &["src/*/app.py"][..], true),
        ("my file.py", &["my file.py"][..], true),
    ] {
        assert_eq!(is_excluded(path, &patterns(exclude)), expected, "{path}");
    }
    assert_eq!(
        exclude_matcher(&patterns(&["dist"])).pattern(),
        Some(r"\A(?:(?s:dist)\z|(?s:dist/.*)\z)")
    );
}

#[test]
fn changed_files_include_untracked_and_skip_vendored_ancestors() {
    let Some(temp) = repo_with_commit("changed") else {
        return;
    };
    let repo = temp.path().join("vendor/myrepo");
    temp.mkdir("vendor/myrepo");
    init_repo(&repo);
    std::fs::write(repo.join("app.py"), "value = 1\n").unwrap();
    commit_all(&repo, "init");
    std::fs::write(repo.join("app.py"), "value = 2\n").unwrap();
    std::fs::write(repo.join("new.py"), "value = 3\n").unwrap();
    temp.write("vendor/myrepo/vendor/lib.py", "x = 1\n");
    with_current_dir(&repo, || {
        assert_eq!(
            discover_changed_files(&[], &[], None),
            Some(vec!["app.py".to_string(), "new.py".to_string()])
        );
    });
}

#[test]
fn changed_lines_report_ranges_and_untracked_markers() {
    let Some(temp) = repo_with_commit("changed-lines") else {
        return;
    };
    temp.write("app.py", "one\ntwo\nthree\n");
    commit_all(temp.path(), "init");
    temp.write("app.py", "one\nchanged\nthree\n");
    temp.write("new.py", "value = 1\n");
    with_current_dir(temp.path(), || {
        let ranges = discover_changed_lines(&[], Some("HEAD")).expect("changed lines");
        assert_eq!(ranges.get("app.py"), Some(&Some(BTreeSet::from_iter([2]))));
        assert_eq!(ranges.get("new.py"), Some(&None));
    });
}

#[test]
fn unchanged_working_directory_reports_nothing() {
    let Some(temp) = repo_with_commit("unchanged") else {
        return;
    };
    temp.write("app.py", "value = 1\n");
    commit_all(temp.path(), "init");
    with_current_dir(temp.path(), || {
        assert_eq!(discover_changed_files(&[], &[], None), Some(Vec::new()));
        assert!(
            discover_changed_lines(&[], Some("HEAD"))
                .expect("changed lines")
                .is_empty()
        );
    });
}
