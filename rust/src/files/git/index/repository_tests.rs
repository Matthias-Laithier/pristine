use super::*;
use crate::files::git::index::Configuration;
use crate::files::test_support::TempDir;

#[test]
fn configuration_reads_core_and_extension_values() {
    let temp = TempDir::new("git-config");
    temp.write(".git/config", "[core]\n\texcludesfile = ~/ignore\n\tbare = false\n");
    temp.write(".git/HEAD", "ref: refs/heads/main\n");
    temp.mkdir(".git/objects");
    temp.mkdir(".git/refs");
    let repository = Repository::discover(temp.path()).expect("repository");
    assert_eq!(repository.git_dir(), temp.path().join(".git"));
    let configuration = Configuration::load(repository.git_dir());
    assert_eq!(configuration.value("core", "excludesfile"), Some("~/ignore"));
    assert!(!configuration.is_bare());
    assert!(!configuration.has_foreign_object_format());
    assert_eq!(repository.index_paths(), Some(Vec::new()));
}

#[test]
fn nested_repositories_require_a_readable_git_directory() {
    let temp = TempDir::new("git-index-nested");
    temp.write("plain/file.py", "value = 1\n");
    assert!(!is_nested_repository(&temp.path().join("plain")));

    temp.mkdir("broken/.git");
    assert!(!is_nested_repository(&temp.path().join("broken")));

    temp.write("missing-target/.git", "gitdir: /nonexistent/pristine-git-dir\n");
    assert!(!is_nested_repository(&temp.path().join("missing-target")));

    temp.mkdir("real/.git/objects");
    temp.mkdir("real/.git/refs");
    temp.write("real/.git/HEAD", "ref: refs/heads/main\n");
    assert!(is_nested_repository(&temp.path().join("real")));

    temp.mkdir("invalid-head/.git/objects");
    temp.mkdir("invalid-head/.git/refs");
    temp.write("invalid-head/.git/HEAD", "not a reference\n");
    assert!(!is_nested_repository(&temp.path().join("invalid-head")));
}
