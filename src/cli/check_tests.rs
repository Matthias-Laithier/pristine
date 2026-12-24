use super::*;
use crate::cli::args::{Cli, Commands};
use crate::services::test_support::TestDirectory;
use clap::Parser;

#[test]
fn changed_file_selection_expands_for_graph_rules_and_topological_triage() {
    let repo = TestDirectory::new("pristine-changed-selection");
    let peer = repo.path().join("peer.rs");
    std::fs::write(&peer, "fn peer() {}\n").unwrap();
    let cli = Cli::try_parse_from(["pristine", "check", "--changed", "--only", "STR-1"]).unwrap();
    let Commands::Check(mut args) = cli.command else {
        panic!("expected check")
    };
    args.paths = vec![repo.path().to_owned()];
    let files = ["changed.rs".into()];
    assert!(graph_files(&args, &[], &files).is_none());
    args.triage = "topo".into();
    let expected = vec![peer.canonicalize().unwrap().to_string_lossy().into_owned()];
    assert_eq!(graph_files(&args, &[], &files), Some(expected.clone()));
    args.triage = "density".into();
    args.only = vec!["DEP-3".into()];
    assert_eq!(graph_files(&args, &[], &files), Some(expected));
    assert!(graph_files(&args, &[], &[]).is_none());
}

#[test]
fn full_repo_root_scan_requires_git_root_match_and_no_subpath() {
    let repo = TestDirectory::new("pristine-root-scan");
    let root = repo.path();
    let sub = root.join("src/sub");
    std::fs::create_dir_all(&sub).unwrap();
    assert!(!is_full_repo_root_scan(&[root.to_owned()], root));
    std::fs::create_dir(root.join(".git")).unwrap();
    assert!(is_full_repo_root_scan(&[root.to_owned()], root));
    assert!(!is_full_repo_root_scan(&[sub], root));
    assert!(!is_full_repo_root_scan(&[root.to_owned(), root.to_owned()], root));
}
