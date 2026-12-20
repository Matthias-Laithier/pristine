use super::run_at;
use super::rust::is_rust_non_production;
use crate::checks::composition::architecture_b::tests::support::{Severity, assert_locations, repo};

#[test]
fn cargo_workspace_member_mod_declarations_are_reachable() {
    let repo = repo(
        "dep12-rust-workspace",
        &[
            ("Cargo.toml", "[workspace]\nmembers = [\"axum-macros\"]\n"),
            ("axum-macros/Cargo.toml", "[package]\nname = \"axum-macros\"\n"),
            ("axum-macros/src/lib.rs", "mod debug_handler;\nmod from_request;\n"),
            ("axum-macros/src/debug_handler.rs", "pub fn debug() {}\n"),
            ("axum-macros/src/from_request/mod.rs", "pub fn from_request() {}\n"),
            ("axum-macros/src/dead.rs", "pub fn dead() {}\n"),
        ],
    );
    let paths = repo.code_paths();
    let findings = run_at(&paths, &paths, &repo.current);
    assert_locations(&findings, &[("axum-macros/src/dead.rs", 1, Severity::Warning)]);
}

#[test]
fn rust_test_support_and_non_production_files_are_exempt() {
    let repo = repo(
        "dep12-rust-non-production",
        &[
            ("src/lib.rs", ""),
            ("src/testing.rs", "pub fn testing() {}\n"),
            ("src/testutil.rs", "pub fn testutil() {}\n"),
            ("src/test_util.rs", "pub fn test_util() {}\n"),
            ("src/test_utils.rs", "pub fn test_utils() {}\n"),
            ("src/test_helpers/mod.rs", "pub fn helper() {}\n"),
            ("benches/bench.rs", "pub fn bench() {}\n"),
            ("examples/demo.rs", "pub fn demo() {}\n"),
            ("build.rs", "fn main() {}\n"),
            ("src/dead.rs", "pub fn dead() {}\n"),
        ],
    );
    let paths = repo.code_paths();
    let findings = run_at(&paths, &paths, &repo.current);
    assert_locations(&findings, &[("src/dead.rs", 1, Severity::Warning)]);
}

#[test]
fn cargo_non_production_paths_are_classified() {
    for path in [
        "benches/bench.rs",
        "examples/demo.rs",
        "build.rs",
        "src/test_helpers/mod.rs",
    ] {
        assert!(is_rust_non_production(path), "{path}");
    }
    assert!(!is_rust_non_production("axum-macros/src/lib.rs"));
}
