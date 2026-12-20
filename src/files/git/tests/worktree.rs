use std::path::PathBuf;

use crate::files::discovery::discover_files;
use crate::files::git::{GIT_ENTRY, UNIGNORED_FILES, ls_files};
use crate::files::test_support::{TempDir, commit_all, git};

fn add_linked_worktree(temp: &TempDir) -> PathBuf {
    let linked = temp.path().join("linked");
    assert!(git(
        temp.path(),
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "linked-branch",
            linked.to_str().unwrap()
        ]
    ));
    assert!(linked.join(GIT_ENTRY).is_file(), "linked worktrees use a .git file");
    linked
}

fn setup_worktree_fixture(temp: &TempDir) -> PathBuf {
    temp.write(".gitignore", "*.tmp\n");
    temp.write("common-ignore", "*.common\n");
    temp.write("worktree-ignore", "*.wt\n");
    for name in ["main.py", "src/lib.py", "src/scratch.tmp"] {
        temp.write(name, "value = 1\n");
    }
    commit_all(temp.path(), "init");
    let common_ignore = temp.path().join("common-ignore");
    assert!(git(
        temp.path(),
        &["config", "core.excludesFile", common_ignore.to_str().unwrap()]
    ));
    add_linked_worktree(temp)
}

#[test]
fn linked_worktree_inherits_common_repository_config() {
    let Some(temp) = TempDir::repository("git-worktree-common") else {
        return;
    };
    let linked = setup_worktree_fixture(&temp);
    temp.write("linked/extra.py", "value = 1\n");
    temp.write("linked/ignored.tmp", "value = 1\n");
    temp.write("linked/from-common.common", "value = 1\n");

    let names = ls_files(&linked, UNIGNORED_FILES.as_slice()).expect("worktree ls_files");
    assert!(names.contains(&"extra.py".to_string()));
    assert!(names.contains(&"src/lib.py".to_string()));
    assert!(!names.contains(&"ignored.tmp".to_string()));
    assert!(!names.contains(&"from-common.common".to_string()));

    let discovered = discover_files(&[linked], &[]);
    assert!(discovered.iter().any(|path| path.ends_with("extra.py")));
    assert!(!discovered.iter().any(|path| path.ends_with("from-common.common")));
}

#[test]
fn linked_worktree_applies_worktree_specific_config() {
    let Some(temp) = TempDir::repository("git-worktree-config") else {
        return;
    };
    let linked = setup_worktree_fixture(&temp);
    assert!(git(temp.path(), &["config", "extensions.worktreeConfig", "true"]));
    let worktree_ignore = temp.path().join("worktree-ignore");
    assert!(git(
        &linked,
        &[
            "config",
            "--worktree",
            "core.excludesFile",
            worktree_ignore.to_str().unwrap()
        ]
    ));
    temp.write("linked/extra.py", "value = 1\n");
    temp.write("linked/from-worktree.wt", "value = 1\n");
    temp.write("main-only.wt", "value = 1\n");

    let linked_names = ls_files(&linked, UNIGNORED_FILES.as_slice()).expect("worktree config ls_files");
    assert!(linked_names.contains(&"extra.py".to_string()));
    assert!(!linked_names.contains(&"from-worktree.wt".to_string()));

    let main_names = ls_files(temp.path(), UNIGNORED_FILES.as_slice()).expect("main ls_files");
    assert!(main_names.contains(&"main-only.wt".to_string()));

    let discovered = discover_files(&[linked], &[]);
    assert!(discovered.iter().any(|path| path.ends_with("extra.py")));
    assert!(!discovered.iter().any(|path| path.ends_with("from-worktree.wt")));
}

#[test]
fn listing_returns_none_outside_a_git_repository() {
    let temp = TempDir::new("git-non-repo");
    temp.write("app.py", "value = 1\n");
    assert!(ls_files(temp.path(), UNIGNORED_FILES.as_slice()).is_none());
}
