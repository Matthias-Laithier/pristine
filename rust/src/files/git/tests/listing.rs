use crate::files::git::{UNIGNORED_FILES, ls_files, ls_files_with_paths};
use crate::files::test_support::{TempDir, git};

const EXPECTED_ROOT_ENTRIES: &[&str] = &[
    ".gitignore",
    "tracked.py",
    "deleted.py",
    "keep.log",
    "sub/keep_nested.py",
    "sub/dropped.log",
    "sub/root-only.py",
    "anchored/other.py",
    ".hidden",
    ".hidden_dir/inside.py",
    "spaced name.py",
    "untracked_dir/file.py",
    "nested-repo/",
];

const EXCLUDED_ROOT_ENTRIES: &[&str] = &[
    "sub/other.log",
    "sub/nested.py",
    "sub/deep.py",
    "root-only.py",
    "anchored/path.py",
    "trailing",
    "escaped file.py",
    "wildcard/x.py",
    "wild/x.py",
    "ignored_dir/hidden.py",
    "nested-repo/ignored.py",
];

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

fn assert_root_listing_members(names: &[String]) {
    for expected in EXPECTED_ROOT_ENTRIES {
        assert!(names.contains(&(*expected).to_string()), "missing {expected}");
    }
    for excluded in EXCLUDED_ROOT_ENTRIES {
        assert!(!names.contains(&(*excluded).to_string()), "unexpected {excluded}");
    }
}

fn assert_sub_listing_members(names: &[String]) {
    for expected in [
        "tracked.py",
        "dropped.log",
        "keep.log",
        "keep_nested.py",
        "root-only.py",
    ] {
        assert!(names.contains(&expected.to_string()), "missing sub/{expected}");
    }
    for excluded in ["nested.py", "other.log", "deep.py"] {
        assert!(!names.contains(&excluded.to_string()), "unexpected sub/{excluded}");
    }
}

#[test]
fn listing_respects_ignore_rules_and_nested_repositories() {
    let Some(temp) = TempDir::repository("git-listing") else {
        return;
    };
    write_ignore_fixture(&temp);
    let root_names = ls_files(temp.path(), UNIGNORED_FILES.as_slice()).expect("root ls_files");
    assert_root_listing_members(&root_names);

    let sub_names = ls_files(&temp.path().join("sub"), UNIGNORED_FILES.as_slice()).expect("sub ls_files");
    assert_sub_listing_members(&sub_names);

    let cached = ls_files(temp.path(), &["--cached"]).expect("cached");
    assert_eq!(
        cached,
        vec![
            ".gitignore".to_string(),
            "deleted.py".to_string(),
            "sub/dropped.log".to_string(),
            "sub/tracked.py".to_string(),
            "tracked.py".to_string(),
        ]
    );
}

#[test]
fn listing_respects_scoped_directories_and_pathspecs() {
    let Some(temp) = TempDir::repository("git-scoped") else {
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

    let scoped = ls_files(&temp.path().join("src"), UNIGNORED_FILES.as_slice()).expect("scoped");
    assert_eq!(scoped, vec!["deep/lib.py".to_string(), "app.py".to_string()]);

    let deep = ls_files(&temp.path().join("src/deep"), UNIGNORED_FILES.as_slice()).expect("deep");
    assert_eq!(deep, vec!["lib.py".to_string()]);

    let targeted =
        ls_files_with_paths(temp.path(), UNIGNORED_FILES.as_slice(), &["src/deep".to_string()]).expect("targeted");
    assert_eq!(targeted, vec!["src/deep/lib.py".to_string()]);
}
