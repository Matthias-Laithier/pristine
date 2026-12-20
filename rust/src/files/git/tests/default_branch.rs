use crate::files::git::{GIT_ENTRY, default_branch};
use crate::files::test_support::{TempDir, commit_all, git};

#[test]
fn default_branch_returns_none_without_origin_refs() {
    let Some(temp) = TempDir::repository("git-default-none") else {
        return;
    };
    temp.write("app.py", "value = 1\n");
    commit_all(temp.path(), "initial");
    assert_eq!(default_branch(temp.path()), None);
}

#[test]
fn default_branch_reads_loose_origin_main_and_master() {
    let Some(temp) = TempDir::repository("git-default-loose") else {
        return;
    };
    temp.write("app.py", "value = 1\n");
    commit_all(temp.path(), "initial");
    assert!(git(temp.path(), &["update-ref", "refs/remotes/origin/master", "HEAD"]));
    assert_eq!(
        default_branch(temp.path()).as_deref(),
        Some("refs/remotes/origin/master")
    );
    assert!(git(temp.path(), &["update-ref", "refs/remotes/origin/main", "HEAD"]));
    assert_eq!(default_branch(temp.path()).as_deref(), Some("refs/remotes/origin/main"));
}

#[test]
fn default_branch_reads_packed_origin_master() {
    let Some(temp) = TempDir::repository("git-default-packed") else {
        return;
    };
    temp.write("app.py", "value = 1\n");
    commit_all(temp.path(), "initial");
    assert!(git(temp.path(), &["update-ref", "refs/remotes/origin/master", "HEAD"]));
    assert!(git(temp.path(), &["pack-refs", "--all"]));
    assert!(!temp.path().join(".git/refs/remotes/origin/master").exists());
    assert_eq!(
        default_branch(temp.path()).as_deref(),
        Some("refs/remotes/origin/master")
    );
}

#[test]
fn default_branch_reads_symbolic_origin_head() {
    let Some(temp) = TempDir::repository("git-default-symbolic") else {
        return;
    };
    temp.write("app.py", "value = 1\n");
    commit_all(temp.path(), "initial");
    assert!(git(temp.path(), &["update-ref", "refs/remotes/origin/develop", "HEAD"]));
    assert!(git(
        temp.path(),
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/develop"
        ]
    ));
    assert_eq!(
        default_branch(temp.path()).as_deref(),
        Some("refs/remotes/origin/develop")
    );
}

#[test]
fn default_branch_falls_back_to_git_for_linked_worktrees() {
    let Some(temp) = TempDir::repository("git-default-worktree") else {
        return;
    };
    temp.write("app.py", "value = 1\n");
    commit_all(temp.path(), "initial");
    assert!(git(temp.path(), &["update-ref", "refs/remotes/origin/main", "HEAD"]));
    let linked = temp.path().join("linked");
    assert!(git(
        temp.path(),
        &["worktree", "add", "--quiet", "-b", "wt", linked.to_str().unwrap()]
    ));
    assert!(linked.join(GIT_ENTRY).is_file());
    assert_eq!(default_branch(&linked).as_deref(), Some("refs/remotes/origin/main"));
}

#[test]
fn default_branch_falls_back_when_loose_origin_main_is_corrupt() {
    let Some(temp) = TempDir::repository("git-default-corrupt-loose") else {
        return;
    };
    temp.write("app.py", "value = 1\n");
    commit_all(temp.path(), "initial");
    assert!(git(temp.path(), &["update-ref", "refs/remotes/origin/master", "HEAD"]));
    temp.write(".git/refs/remotes/origin/main", "not-a-valid-oid\n");
    assert_eq!(
        default_branch(temp.path()).as_deref(),
        Some("refs/remotes/origin/master")
    );
}
