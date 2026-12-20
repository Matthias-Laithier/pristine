use std::path::{Path, PathBuf};

use rustc_hash::{FxHashMap, FxHashSet};

use crate::files::git::{
    UNIGNORED_FILES, cache_ls_files, changed_files, changed_line_ranges, content_edited, default_branch,
    edited_since_default_branch, is_complete_history, ls_files, ls_files_with_paths, parse_unified_hunks,
    parse_unified_hunks_map, ref_exists, repository_root, tracked_files, unescape_git_path,
};
use crate::files::test_support::{TempDir, commit_all, git};

fn range_of(ranges: &[(PathBuf, Option<FxHashSet<u32>>)], path: &Path) -> Option<FxHashSet<u32>> {
    ranges
        .iter()
        .find(|(candidate, _)| candidate == path)
        .map(|(_, lines)| lines.clone())
        .expect("range entry")
}

fn assert_repository_roots(temp: &TempDir) {
    for path in [
        temp.path().to_path_buf(),
        temp.path().join("pkg"),
        temp.path().join("missing"),
    ] {
        assert_eq!(
            repository_root(&path),
            Some(temp.path().to_path_buf()),
            "{}",
            path.display()
        );
    }
    assert!(ref_exists(temp.path(), "HEAD"));
    assert!(!ref_exists(temp.path(), "refs/heads/missing"));
}

fn assert_cached_listing(temp: &TempDir) {
    let cached = cache_ls_files();
    let first = ls_files(temp.path(), &UNIGNORED_FILES).expect("ls-files");
    let second = ls_files(temp.path(), &UNIGNORED_FILES).expect("cached ls-files");
    assert_eq!(first, second);
    let scoped = ls_files_with_paths(temp.path(), &UNIGNORED_FILES, &["pkg".to_string()]).expect("scoped ls-files");
    assert_eq!(scoped, vec!["pkg/mod.py".to_string()]);
    drop(cached);
}

#[test]
fn repository_queries_use_git_when_available() {
    let Some(temp) = TempDir::repository("git-repo") else {
        return;
    };
    temp.write("app.py", "value = 1\n");
    temp.mkdir("pkg");
    temp.write("pkg/mod.py", "value = 2\n");
    commit_all(temp.path(), "initial");
    assert_repository_roots(&temp);
    assert!(is_complete_history(temp.path()));
    let tracked = tracked_files(temp.path()).expect("tracked files");
    assert!(tracked.contains("app.py"));
    assert!(tracked.contains("pkg/mod.py"));
    assert_cached_listing(&temp);
    temp.write("untracked.py", "value = 3\n");
    assert_eq!(
        changed_files(temp.path(), None).expect("changed files"),
        vec![temp.path().join("untracked.py")]
    );
}

#[test]
fn changed_lines_and_edited_files_track_working_tree_changes() {
    let Some(temp) = TempDir::repository("git-diff") else {
        return;
    };
    temp.write("app.py", "one\ntwo\nthree\n");
    commit_all(temp.path(), "initial");
    assert!(git(temp.path(), &["update-ref", "refs/remotes/origin/main", "HEAD"]));
    assert_eq!(default_branch(temp.path()).as_deref(), Some("refs/remotes/origin/main"));

    temp.write("app.py", "one\nchanged\nthree\n");
    temp.write("untracked.py", "new = 1\n");
    let ranges = changed_line_ranges(temp.path(), None).expect("ranges");
    assert_eq!(
        range_of(&ranges, &temp.path().join("app.py")),
        Some(FxHashSet::from_iter([2]))
    );
    assert_eq!(range_of(&ranges, &temp.path().join("untracked.py")), None);

    let edited = edited_since_default_branch(temp.path(), &[]).expect("edited");
    assert!(edited.contains("app.py"));
    assert!(!edited.contains("untracked.py"));
    assert!(changed_line_ranges(temp.path(), Some("refs/heads/missing")).is_none());
}

#[test]
fn changed_files_report_modified_tracked_and_untracked_names() {
    let Some(temp) = TempDir::repository("git-changed") else {
        return;
    };
    temp.write("app.py", "one\ntwo\n");
    commit_all(temp.path(), "initial");
    temp.write("app.py", "one\nthree\n");
    temp.write("added.py", "value = 1\n");
    assert_eq!(
        changed_files(temp.path(), None).expect("changed files"),
        vec![temp.path().join("added.py"), temp.path().join("app.py")]
    );
}

#[test]
fn unified_hunks_ignore_body_headers_and_unescape_paths() {
    let temp = TempDir::new("hunks");
    let root = temp.path();
    let patch = concat!(
        "diff --git a/real.py b/real.py\n--- a/real.py\n+++ b/real.py\n@@ -1,0 +2,2 @@\n+++ b/hijack.py\n+x = 1\ndiff --git a/my file.py b/my file.py\n--- a/my file.py\t\n+++ b/my file.py\t\n@@ -1 +1 @@\n-a\n+b\ndiff --git \"a/dir/\\303\\251.py\" \"b/dir/\\30",
        "3\\251.py\"\n--- \"a/dir/\\303\\251.py\"\n+++ \"b/dir/\\303\\251.py\"\n@@ -0,0 +1,1 @@\n+c\n",
    );
    let parsed: FxHashMap<PathBuf, FxHashSet<u32>> = parse_unified_hunks(root, patch).into_iter().collect();
    assert!(!parsed.contains_key(&root.join("hijack.py")));
    assert_eq!(parsed[&root.join("real.py")], FxHashSet::from_iter([2, 3]));
    assert_eq!(parsed[&root.join("my file.py")], FxHashSet::from_iter([1]));
    assert_eq!(parsed[&root.join("dir/é.py")], FxHashSet::from_iter([1]));
}

#[test]
fn unified_hunks_track_deletions_and_multiple_files() {
    let temp = TempDir::new("hunks-2");
    let patch = "diff --git a/one.py b/one.py\n--- a/one.py\n+++ b/one.py\n@@ -5,2 +5,0 @@\n-old\n-old\n@@ -10 +9 @@\n-gone\n+new\ndiff --git a/two.py b/two.py\n--- a/two.py\n+++ b/two.py\n@@ -1,0 +1,3 @@\n+a\n+b\n+c\n";
    let parsed: FxHashMap<PathBuf, FxHashSet<u32>> = parse_unified_hunks(temp.path(), patch).into_iter().collect();
    assert_eq!(parsed[&temp.path().join("one.py")], FxHashSet::from_iter([9]));
    assert_eq!(parsed[&temp.path().join("two.py")], FxHashSet::from_iter([1, 2, 3]));
}

#[test]
fn unescape_and_numstat_helpers_match_git_output() {
    assert_eq!(unescape_git_path(r"dir/\303\251.py"), "dir/é.py");
    assert_eq!(unescape_git_path(r"a\tb"), "a\tb");
    assert_eq!(unescape_git_path(r"a\\b"), "a\\b");
    assert_eq!(unescape_git_path(r"a\qb"), r"a\qb");
    assert!(content_edited("1\t0\tapp.py"));
    assert!(content_edited("0\t2\tapp.py"));
    assert!(!content_edited("0\t0\tapp.py"));
    assert!(!content_edited("malformed"));
}

#[test]
fn hunk_maps_keep_first_appearance_order() {
    let temp = TempDir::new("hunks-map");
    let patch = "diff --git a/second.py b/second.py\n--- a/second.py\n+++ b/second.py\n@@ -1 +1,2 @@\n+a\n+b\n";
    let map = parse_unified_hunks_map(temp.path(), patch);
    assert_eq!(map.len(), 1);
    assert!(map.contains_key(&temp.path().join("second.py")));
    assert_eq!(
        std::collections::BTreeSet::from_iter([1, 2]),
        map[&temp.path().join("second.py")].iter().copied().collect()
    );
}

#[test]
fn overflowing_hunk_numbers_are_rejected_without_fabricating_lines() {
    let temp = TempDir::new("hunks-overflow");
    let patch = concat!(
        "diff --git a/overflow.py b/overflow.py\n",
        "--- a/overflow.py\n",
        "+++ b/overflow.py\n",
        "@@ -1,999999999999999999999999 +1,2 @@\n",
        "@@ -1,1 +999999999999999999999999,1 @@\n",
        "@@ -1,1 +5,999999999999999999999999 @@\n",
        "@@ -1,1 +3,2 @@\n",
        "+ok\n",
        "+ok2\n",
    );
    let map = parse_unified_hunks_map(temp.path(), patch);
    assert_eq!(map[&temp.path().join("overflow.py")], FxHashSet::from_iter([3, 4]));
}
