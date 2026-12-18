use crate::files::git::GIT_ENTRY;
use crate::files::git::UNIGNORED_FILES;
use crate::files::git::listing::native_ls_files;
use crate::files::test_support::{TempDir, commit_all, git};

use super::listing::assert_matches_git;

fn add_linked_worktree(temp: &TempDir) -> std::path::PathBuf {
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

#[test]
fn native_listing_matches_git_in_a_linked_worktree() {
    let Some(temp) = TempDir::repository("native-worktree") else {
        return;
    };
    temp.write(".gitignore", "*.tmp\n");
    for name in ["main.py", "src/lib.py", "src/scratch.tmp"] {
        temp.write(name, "value = 1\n");
    }
    commit_all(temp.path(), "init");
    let linked = add_linked_worktree(&temp);
    temp.write("linked/extra.py", "value = 1\n");
    temp.write("linked/ignored.tmp", "value = 1\n");
    assert_matches_git(&linked);
    let names = native_ls_files(&linked, UNIGNORED_FILES.as_slice(), &[]).expect("native in worktree");
    assert!(names.contains(&"extra.py".to_string()));
    assert!(!names.contains(&"ignored.tmp".to_string()));
    assert!(names.contains(&"src/lib.py".to_string()));
}

#[test]
fn native_listing_matches_git_with_a_configured_excludes_file() {
    let Some(temp) = TempDir::repository("native-excludes") else {
        return;
    };
    temp.write("custom-ignore", "*.secret\n!public.secret\n");
    assert!(git(
        temp.path(),
        &[
            "config",
            "core.excludesFile",
            temp.path().join("custom-ignore").to_str().unwrap()
        ]
    ));
    for name in ["app.py", "hidden.secret", "public.secret", "nested/other.secret"] {
        temp.write(name, "value = 1\n");
    }
    assert!(git(temp.path(), &["add", "app.py"]));
    assert_matches_git(temp.path());
    let names = native_ls_files(temp.path(), UNIGNORED_FILES.as_slice(), &[]).expect("native");
    assert!(!names.contains(&"hidden.secret".to_string()));
    assert!(names.contains(&"public.secret".to_string()));
}

#[test]
fn native_listing_falls_back_outside_what_it_models() {
    let temp = TempDir::new("native-fallback");
    temp.write("app.py", "value = 1\n");
    assert!(native_ls_files(temp.path(), UNIGNORED_FILES.as_slice(), &[]).is_none());
    for (options, paths, case) in [
        (&["--ignored"][..], Vec::new(), "unsupported option"),
        (&["--others"][..], Vec::new(), "untracked without exclude-standard"),
        (UNIGNORED_FILES.as_slice(), vec!["*.py".to_string()], "glob pathspec"),
        (
            UNIGNORED_FILES.as_slice(),
            vec!["../outside".to_string()],
            "escaping pathspec",
        ),
    ] {
        assert!(native_ls_files(temp.path(), options, &paths).is_none(), "{case}");
    }
}
