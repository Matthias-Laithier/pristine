use std::path::Path;

use crate::files::discovery::discover_files;
use crate::files::git::{UNIGNORED_FILES, cache_ls_files, ls_files};
use crate::files::test_support::{TempDir, commit_all, git};

use super::config::parse_git_config;
use super::context::is_ignored_dir;
use super::ignore::IgnoreRules;
use super::index::parse_index_bytes;
use super::{fast_git_files, store_ls_files_cache};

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

fn seed_parity_repo(temp: &TempDir) {
    temp.write(".gitignore", "# comment\n*.log\n/root-only.py\nbuild/\n**/deep.tmp\n");
    temp.write("sub/.gitignore", "local.txt\n");
    let files = [
        "app.py",
        "untracked.py",
        "drop.log",
        "root-only.py",
        "sub/root-only.py",
        "sub/keep.py",
        "sub/local.txt",
        "sub/deep.tmp",
        "build/out.py",
        "build/forced.py",
        "node_modules/pkg/index.js",
        ".hidden",
        "deleted.py",
    ];
    for name in files {
        temp.write(name, "x = 1\n");
    }
    assert!(git(
        temp.path(),
        &["add", "-f", "app.py", "build/forced.py", "deleted.py"]
    ));
    std::fs::remove_file(temp.path().join("deleted.py")).unwrap();
}

#[test]
fn fast_path_matches_git_ls_files_across_tracked_ignored_and_subdirectories() {
    let Some(temp) = TempDir::repository("fast-git-parity") else {
        return;
    };
    seed_parity_repo(&temp);
    assert_eq!(fast_sorted_names(temp.path()), Some(git_expected_files(temp.path())));
    assert_eq!(
        fast_sorted_names(&temp.path().join("sub")),
        Some(git_expected_files(&temp.path().join("sub")))
    );
    assert_eq!(
        fast_sorted_names(&temp.path().join("build")),
        Some(git_expected_files(&temp.path().join("build")))
    );
}

#[test]
fn fast_path_handles_fresh_repo_without_index_and_ignorecase() {
    let Some(temp) = TempDir::repository("fast-git-fresh") else {
        return;
    };
    assert!(git(temp.path(), &["config", "core.ignorecase", "true"]));
    temp.write(".gitignore", "*.LOG\nBuild/\nSub/Secret.PY\n");
    for name in ["app.py", "debug.log", "build/out.py", "sub/secret.py", "sub/keep.py"] {
        temp.write(name, "x = 1\n");
    }
    assert_eq!(fast_sorted_names(temp.path()), Some(git_expected_files(temp.path())));
}

#[test]
fn fast_path_populates_shared_ls_files_cache() {
    let Some(temp) = TempDir::repository("fast-git-cache") else {
        return;
    };
    temp.write("app.py", "x = 1\n");
    assert!(git(temp.path(), &["add", "app.py"]));
    let _guard = cache_ls_files();
    let entries = fast_git_files(temp.path()).expect("fast_git_files");
    store_ls_files_cache(temp.path(), &entries);
    let cached = ls_files(temp.path(), &UNIGNORED_FILES).expect("cached ls-files");
    assert_eq!(cached, vec!["app.py".to_string()]);
}

#[test]
fn fast_path_bails_out_on_unsupported_pattern_nested_repo_worktree_and_special_configs() {
    let Some(temp) = TempDir::repository("fast-git-bailout") else {
        return;
    };
    temp.write("app.py", "x = 1\n");
    temp.write(".gitignore", "*.log\n[!a].py\n");
    assert!(fast_git_files(temp.path()).is_none());

    temp.write(".gitignore", "*.log\n");
    temp.mkdir("nested/.git");
    assert!(fast_git_files(temp.path()).is_none());
    std::fs::remove_dir(temp.path().join("nested/.git")).unwrap();

    temp.write(".gitmodules", "");
    assert_eq!(fast_sorted_names(temp.path()), Some(git_expected_files(temp.path())));
    std::fs::remove_file(temp.path().join(".gitmodules")).unwrap();

    commit_all(temp.path(), "init");
    let linked = temp.path().join("linked");
    assert!(git(
        temp.path(),
        &["worktree", "add", "-q", "-b", "wt", linked.to_str().unwrap()]
    ));
    assert!(fast_git_files(&linked).is_none());
}

#[test]
fn ignore_and_config_parsers_reject_unsupported_constructs() {
    for pattern in [
        "[!a].py\n",
        "[^a].py\n",
        "[[:alpha:]].py\n",
        "[:alpha:].py\n",
        "unclosed[.py\n",
        "unmatched].py\n",
        "[z-a].py\n",
        "[A-z].py\n",
        "[a-].py\n",
        "[].py\n",
        "escaped\\ file\n",
        "{a,b}.py\n",
    ] {
        assert!(IgnoreRules::from_str(pattern, "", false).is_none(), "{pattern}");
    }
    assert!(IgnoreRules::from_str("!keep.py\n", "", false).is_some());
    assert!(IgnoreRules::from_str("*.py[cod]\n", "", false).is_some());
    assert!(IgnoreRules::from_str("report.[0-9]*.json\n", "", false).is_some());
    assert!(IgnoreRules::from_str("*.log\n", "", false).is_some());
    assert!(parse_git_config("[core]\n\tbare = true\n").is_none());
    assert!(parse_git_config("[core]\n\texcludesFile = foo\n").is_none());
    assert!(parse_git_config("[include]\n\tpath = other\n").is_none());
    assert!(parse_git_config("[includeIf \"gitdir:/tmp/\"]\n\tpath = other\n").is_none());
    assert_eq!(parse_git_config("[core]\n\tignorecase = true\n"), Some(Some(true)));
}

#[test]
fn index_parser_rejects_invalid_headers_and_records_gitlinks() {
    assert!(parse_index_bytes(b"NOPE\x00\x00\x00\x02\x00\x00\x00\x00").is_none());
    assert!(parse_index_bytes(b"DIRC\x00\x00\x00\x04\x00\x00\x00\x00").is_none());
    let mut gitlink = vec![0u8; 12 + 64 + 20];
    gitlink[0..8].copy_from_slice(b"DIRC\x00\x00\x00\x02");
    gitlink[11] = 1;
    gitlink[12 + 24..12 + 28].copy_from_slice(&0o160000u32.to_be_bytes());
    gitlink[12 + 62] = b'a';
    let parsed = parse_index_bytes(&gitlink).expect("gitlink index");
    assert!(parsed.tracked.is_empty() && parsed.gitlinks.contains("a"));
}

#[test]
fn config_parser_handles_valueless_booleans_and_split_index() {
    assert!(parse_git_config("[core]\n\tbare = yes\n").is_none());
    assert!(parse_git_config("[core]\n\tbare\n").is_none());
    assert!(parse_git_config("[core]\n\tsplitIndex = true\n").is_none());
    assert_eq!(
        parse_git_config("[core]\n\tignorecase = false\n\tignorecase\n"),
        Some(Some(true))
    );
}

#[test]
fn fast_path_bails_out_on_split_index_and_discover_files_falls_back() {
    let Some(temp) = TempDir::repository("fast-git-split-index") else {
        return;
    };
    temp.write(".gitignore", "*.log\n");
    temp.write("app.py", "x = 1\n");
    temp.write("forced.log", "keep\n");
    assert!(git(temp.path(), &["add", "app.py"]));
    assert!(git(temp.path(), &["add", "-f", "forced.log"]));
    assert!(git(temp.path(), &["update-index", "--split-index"]));
    assert!(fast_git_files(temp.path()).is_none());
    let discovered = discover_files(&[temp.path().to_path_buf()], &[]);
    assert!(discovered.iter().any(|path| path.ends_with("forced.log")));
}
