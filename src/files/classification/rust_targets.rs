use std::path::Path;

const RUST_NON_PRODUCTION_DIRS: &[&str] = &["benches", "examples", "test_helpers"];
const RUST_NON_PRODUCTION_FILES: &[&str] = &["build.rs", "testutil.rs", "test_util.rs", "test_utils.rs", "testing.rs"];
pub const RUST_TEST_SUPPORT_FILES: &[&str] = &["tests.rs", "test_support.rs", "tests_support.rs"];

pub fn is_non_production_rust_target(path: impl AsRef<Path>) -> bool {
    let path = path.as_ref();
    let file_name = path.file_name().and_then(|name| name.to_str());
    file_name.is_some_and(|name| RUST_NON_PRODUCTION_FILES.contains(&name))
        || path
            .components()
            .filter_map(|component| component.as_os_str().to_str())
            .any(|name| RUST_NON_PRODUCTION_DIRS.contains(&name))
}

pub fn is_non_production_rust_or_test_support_target(path: impl AsRef<Path>) -> bool {
    let path = path.as_ref();
    let file_name = path.file_name().and_then(|name| name.to_str());
    is_non_production_rust_target(path)
        || file_name.is_some_and(|name| RUST_TEST_SUPPORT_FILES.contains(&name) || name.ends_with("_tests.rs"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust_non_production_targets_preserve_both_exemption_sets() {
        for path in [
            "build.rs",
            "crate/build.rs",
            "src/testutil.rs",
            "src/test_util.rs",
            "src/test_utils.rs",
            "src/testing.rs",
            "benches/bench.rs",
            "examples/demo.rs",
            "src/test_helpers/mod.rs",
        ] {
            assert!(is_non_production_rust_target(path), "{path}");
            assert!(is_non_production_rust_or_test_support_target(path), "{path}");
        }
        for path in [
            "src/tests.rs",
            "src/test_support.rs",
            "src/tests_support.rs",
            "src/orders_tests.rs",
        ] {
            assert!(!is_non_production_rust_target(path), "{path}");
            assert!(is_non_production_rust_or_test_support_target(path), "{path}");
        }
        for path in ["src/lib.rs", "src/testing_helper.rs", "src/tests_extra.rs"] {
            assert!(!is_non_production_rust_target(path), "{path}");
            assert!(!is_non_production_rust_or_test_support_target(path), "{path}");
        }
    }
}
