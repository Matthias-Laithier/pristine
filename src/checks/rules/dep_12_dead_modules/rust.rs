use crate::imports::paths::{basename, dirname};
use crate::imports::rust_imports::is_rust_test_support;

const SOURCE_ROOTS: &[&str] = &["main.rs", "lib.rs"];
const TARGET_DIRECTORIES: &[&str] = &["bin", "examples", "benches", "fuzz_targets"];
const NON_PRODUCTION_FILES: &[&str] = &[
    "test.rs",
    "testing.rs",
    "testutil.rs",
    "test_util.rs",
    "test_utils.rs",
    "mocks.rs",
    "mocked.rs",
    "build.rs",
];
const NON_PRODUCTION_DIRECTORIES: &[&str] = &["test_helpers", "benches", "examples", "fuzz_targets"];

pub(super) fn is_rust_root(path: &str) -> bool {
    if !path.ends_with(".rs") {
        return false;
    }
    let name = basename(path);
    let directory = dirname(path);
    if name == "build.rs" || SOURCE_ROOTS.contains(&name) {
        return true;
    }
    directory.split('/').any(|part| TARGET_DIRECTORIES.contains(&part))
}

pub(super) fn is_rust_non_production(path: &str) -> bool {
    if !path.ends_with(".rs") {
        return false;
    }
    is_rust_test_support(path)
        || NON_PRODUCTION_FILES.contains(&basename(path))
        || path.split('/').any(|part| NON_PRODUCTION_DIRECTORIES.contains(&part))
}
