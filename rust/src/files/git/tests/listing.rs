use std::path::Path;

use crate::files::git::UNIGNORED_FILES;
use crate::files::git::listing::native_ls_files;
use crate::files::git::process::spawned_ls_files;
use crate::files::test_support::{TempDir, git};

pub(super) fn assert_matches_git(directory: &Path) {
    for options in [
        UNIGNORED_FILES.as_slice(),
        &["--cached"],
        &["--others", "--exclude-standard"],
    ] {
        for paths in [Vec::new(), vec!["sub".to_string()], vec!["sub/nested.py".to_string()]] {
            let spawned = spawned_ls_files(directory, options, &paths).expect("git ls-files");
            let native = native_ls_files(directory, options, &paths).expect("native ls-files");
            assert_eq!(
                native,
                spawned,
                "options {options:?} paths {paths:?} in {}",
                directory.display()
            );
        }
    }
}

fn write_ignore_rules(temp: &TempDir) {
    temp.write(
        ".gitignore",
        "# comment\n*.log\n!keep.log\n/root-only.py\nanchored/path.py\nignored_dir/\n**/deep.py\nwild*/x.py\ntrailing   \nescaped\\ file.py\n",
    );
    temp.write("sub/.gitignore", "nested.py\n!keep_nested.py\n");
}

fn write_listing_files(temp: &TempDir) {
    let names = "tracked.py sub/dropped.log sub/keep.log sub/nested.py sub/keep_nested.py sub/tracked.py \
                 sub/deep.py anchored/path.py anchored/other.py ignored_dir/hidden.py wildcard/x.py wild/x.py \
                 root-only.py sub/root-only.py trailing keep.log sub/other.log .hidden \
                 .hidden_dir/inside.py";
    for name in names.split_whitespace() {
        temp.write(name, "value = 1\n");
    }
    temp.write("escaped file.py", "value = 1\n");
    temp.write("spaced name.py", "value = 1\n");
}

fn write_nested_repository(temp: &TempDir) {
    temp.mkdir("sub/empty");
    temp.write("untracked_dir/file.py", "value = 1\n");
    temp.mkdir("nested-repo/.git/objects");
    temp.mkdir("nested-repo/.git/refs");
    temp.write("nested-repo/.git/HEAD", "ref: refs/heads/main\n");
    temp.write("nested-repo/ignored.py", "value = 1\n");
}

fn stage_tracked_files(temp: &TempDir) {
    assert!(git(
        temp.path(),
        &[
            "add",
            "-f",
            ".gitignore",
            "tracked.py",
            "sub/tracked.py",
            "sub/dropped.log"
        ]
    ));
    temp.write("deleted.py", "value = 1\n");
    assert!(git(temp.path(), &["add", "deleted.py"]));
    std::fs::remove_file(temp.path().join("deleted.py")).unwrap();
}

fn write_ignore_fixture(temp: &TempDir) {
    write_ignore_rules(temp);
    write_listing_files(temp);
    write_nested_repository(temp);
    stage_tracked_files(temp);
}

fn assert_listing_members(temp: &TempDir) {
    let names = native_ls_files(temp.path(), UNIGNORED_FILES.as_slice(), &[]).expect("native");
    for name in [
        "keep.log",
        "sub/keep_nested.py",
        ".hidden",
        "sub/dropped.log",
        "nested-repo/",
        "deleted.py",
    ] {
        assert!(names.contains(&name.to_string()), "{name}");
    }
    for name in [
        "sub/other.log",
        "trailing",
        "ignored_dir/hidden.py",
        "nested-repo/ignored.py",
    ] {
        assert!(!names.contains(&name.to_string()), "{name}");
    }
}

#[test]
fn native_listing_matches_git_for_ignore_rules_and_nested_content() {
    let Some(temp) = TempDir::repository("native-listing") else {
        return;
    };
    write_ignore_fixture(&temp);
    assert_matches_git(temp.path());
    assert_matches_git(&temp.path().join("sub"));
    assert_listing_members(&temp);
}

#[test]
fn native_listing_matches_git_for_scoped_directories_and_pathspecs() {
    let Some(temp) = TempDir::repository("native-scoped") else {
        return;
    };
    temp.write(".gitignore", "*.tmp\n");
    for name in [
        "top.py",
        "src/app.py",
        "src/deep/lib.py",
        "src/scratch.tmp",
        "docs/readme.md",
    ] {
        temp.write(name, "value = 1\n");
    }
    assert!(git(temp.path(), &["add", "top.py", "src/app.py"]));
    assert_matches_git(temp.path());
    assert_matches_git(&temp.path().join("src"));
    assert_matches_git(&temp.path().join("src/deep"));
    let scoped = native_ls_files(&temp.path().join("src"), UNIGNORED_FILES.as_slice(), &[]).expect("scoped");
    assert_eq!(scoped, vec!["deep/lib.py".to_string(), "app.py".to_string()]);
    assert!(!scoped.iter().any(|name| name.contains("scratch.tmp")));
    let targeted =
        native_ls_files(temp.path(), UNIGNORED_FILES.as_slice(), &["src/deep".to_string()]).expect("targeted");
    let spawned =
        spawned_ls_files(temp.path(), UNIGNORED_FILES.as_slice(), &["src/deep".to_string()]).expect("git targeted");
    assert_eq!(targeted, spawned);
}
