//! Repository path roles: vendored, cached, and test material.
//!
//! Port of `pristine/files/path_roles.py`. Directory membership is matched
//! case-sensitively; folder names checked by `holds_test_material` are folded
//! to lowercase exactly like the Python version.

use std::ffi::OsStr;
use std::path::{Component, Path};
use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::FxHashSet;

use crate::files::paths::python_name;

pub static VENDORED_DIRECTORIES: LazyLock<FxHashSet<&'static str>> = LazyLock::new(|| {
    [
        "node_modules",
        "bower_components",
        "vendor",
        "third_party",
        ".venv",
        "venv",
        "site-packages",
        ".mistral",
    ]
    .into_iter()
    .collect()
});

pub static CACHE_DIRECTORIES: LazyLock<FxHashSet<&'static str>> =
    LazyLock::new(|| ["__pycache__"].into_iter().collect());

pub const RESULT_CACHE_DIRECTORY: &str = ".pristine_cache";

pub const TEST_FILE_NAME_PATTERN: &str = r"test_.+\.py|.+_test\.(py|[cm]?[jt]sx?)|.+\.(test|spec|cy)\.[cm]?[jt]sx?";

pub static TEST_FILE_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"\A(?:{TEST_FILE_NAME_PATTERN})\z")).expect("test file name pattern"));

pub const TEST_FOLDER_PATTERN: &str = r"(.+[-_.])?(tests?|e2e)|testing|specs?|__tests__|cypress";

pub static TEST_FOLDER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"\A(?:{TEST_FOLDER_PATTERN})\z")).expect("test folder pattern"));

pub const JEST_TEST_FOLDER: &str = "__tests__";

pub static TEST_SUPPORT_FOLDERS: LazyLock<FxHashSet<&'static str>> = LazyLock::new(|| {
    ["__mocks__", "testdata", "fixtures", "__fixtures__", "__snapshots__"]
        .into_iter()
        .collect()
});

pub const PYTEST_CONFTEST: &str = "conftest.py";

fn parent_components(path: &Path) -> Vec<&OsStr> {
    let mut components: Vec<Component<'_>> = path.components().collect();
    components.pop();
    components
        .into_iter()
        .filter_map(|component| match component {
            Component::Normal(name) => Some(name),
            _ => None,
        })
        .collect()
}

fn has_directory(path: &Path, directories: &FxHashSet<&'static str>) -> bool {
    parent_components(path)
        .into_iter()
        .any(|name| name.to_str().is_some_and(|name| directories.contains(name)))
}

/// `path_roles.is_vendored`.
pub fn is_vendored(path: impl AsRef<Path>) -> bool {
    has_directory(path.as_ref(), &VENDORED_DIRECTORIES)
}

/// `path_roles.is_cache`.
pub fn is_cache(path: impl AsRef<Path>) -> bool {
    has_directory(path.as_ref(), &CACHE_DIRECTORIES)
}

/// `path_roles.is_test_folder`.
pub fn is_test_folder(name: &str) -> bool {
    TEST_FOLDER.is_match(&name.to_lowercase())
}

/// `path_roles.holds_test_material`.
pub fn holds_test_material(name: &str) -> bool {
    is_test_folder(name) || TEST_SUPPORT_FOLDERS.contains(name.to_lowercase().as_str())
}

/// `path_roles.is_test_file`.
pub fn is_test_file(path: impl AsRef<Path>) -> bool {
    let path = path.as_ref();
    let path_text = path.to_string_lossy();
    let name = python_name(&path_text);
    TEST_FILE_NAME.is_match(name)
        || parent_components(path)
            .into_iter()
            .any(|component| component == OsStr::new(JEST_TEST_FOLDER))
}

/// `path_roles.is_test_path`.
pub fn is_test_path(path: impl AsRef<Path>) -> bool {
    let path = path.as_ref();
    let in_test_material = parent_components(path)
        .into_iter()
        .any(|component| component.to_str().is_some_and(holds_test_material));
    let path_text = path.to_string_lossy();
    in_test_material || is_test_file(path) || python_name(&path_text) == PYTEST_CONFTEST
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vendored_and_cache_directories_are_detected_in_ancestors_only() {
        assert!(is_vendored("vendor/library.py"));
        assert!(is_vendored("a/node_modules/lib/index.js"));
        assert!(is_vendored(".venv/lib/site-packages/pkg/mod.py"));
        assert!(is_vendored("third_party/code.c"));
        assert!(!is_vendored("src/vendor.py"));
        assert!(!is_vendored("vendor"));
        assert!(!is_vendored("src/main.py"));

        assert!(is_cache("__pycache__/compiled.pyc"));
        assert!(is_cache("pkg/__pycache__/x.pyc"));
        assert!(!is_cache("pkg/cached.py"));
        assert!(!is_cache("__pycache__"));
    }

    #[test]
    fn test_folders_match_full_names_case_insensitively() {
        for name in [
            "test",
            "tests",
            "unit-tests",
            "e2e",
            "testing",
            "spec",
            "specs",
            "__tests__",
            "cypress",
            "Test",
        ] {
            assert!(is_test_folder(name), "{name}");
        }
        for name in ["contest", "latest", "tests2", "specification", "src"] {
            assert!(!is_test_folder(name), "{name}");
        }
    }

    #[test]
    fn test_support_folders_hold_test_material() {
        for name in [
            "__mocks__",
            "testdata",
            "fixtures",
            "__fixtures__",
            "__snapshots__",
            "FIXTURES",
        ] {
            assert!(holds_test_material(name), "{name}");
        }
        assert!(!holds_test_material("src"));
        assert!(!holds_test_material("fixture"));
    }

    #[test]
    fn test_file_names_follow_the_python_patterns() {
        for name in [
            "test_orders.py",
            "orders_test.py",
            "orders_test.js",
            "orders_test.tsx",
            "orders.test.ts",
            "orders.spec.jsx",
            "orders.cy.mjs",
        ] {
            assert!(is_test_file(name), "{name}");
        }
        for name in ["contest.py", "orders_tests.py", "orders.test", "test.py", "testing.py"] {
            assert!(!is_test_file(name), "{name}");
        }
        assert!(is_test_file("__tests__/orders.js"));
        assert!(!is_test_file("src/orders.ts"));
    }

    #[test]
    fn test_paths_cover_material_files_and_conftest() {
        assert!(is_test_path("tests/orders.py"));
        assert!(is_test_path("src/orders/test_orders.py"));
        assert!(is_test_path("__tests__/orders.js"));
        assert!(is_test_path("fixtures/data.json"));
        assert!(is_test_path("conftest.py"));
        assert!(!is_test_path("src/orders.py"));
        assert!(!is_test_path("src/contest.py"));
    }
}
