mod python;
mod rust_cache;
mod rust_dependencies;
mod rust_manifests;
mod scripts;

use super as declared_deps;
use crate::checks::composition::architecture_b::tests::support::{
    Finding, RepoCase, Severity, TempRepo, assert_cached_parity, assert_locations, repo, rust_repo,
};

pub(super) fn run(repo: &TempRepo) -> Vec<Finding> {
    let paths = repo.code_paths();
    declared_deps::run_at(&paths, &repo.current)
}

pub(super) fn check_dep15_cases(cases: &[RepoCase<'_>]) {
    for (label, files, expected) in cases {
        let repo = repo(label, files);
        let paths = repo.code_paths();
        let findings = run(&repo);
        assert_locations(&findings, expected);
        assert_cached_parity(&repo, &paths, findings);
    }
}

pub(super) type RustCase<'a> = (
    &'a str,
    &'a str,
    &'a [(&'a str, &'a str)],
    &'a [(&'a str, usize, Severity)],
);

pub(super) fn check_rust_cases(cases: &[RustCase<'_>]) {
    for (label, manifest, files, expected) in cases {
        let repo = rust_repo(label, manifest, files);
        assert_locations(&repo.findings(), expected);
    }
}
