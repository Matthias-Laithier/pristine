use std::ffi::OsStr;
use std::path::{Component, Path};
use std::sync::LazyLock;

use rustc_hash::FxHashSet;

use crate::files::paths::python_name;

use super::consts::NamePattern;

pub const RESULT_CACHE_DIRECTORY: &str = ".pristine_cache";
pub const TEST_FILE_NAME_PATTERN: &str =
    r"test_.+\.(py|rs)|.+_test\.(py|rs|[cm]?[jt]sx?)|.+_tests\.rs|tests\.rs|.+\.(test|spec|cy)\.[cm]?[jt]sx?";
pub const TEST_FOLDER_PATTERN: &str = r"(.+[-_.])?(tests?|e2e)|testing|specs?|__tests__|cypress";
pub const JEST_TEST_FOLDER: &str = "__tests__";
pub const PYTEST_CONFTEST: &str = "conftest.py";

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

pub static TEST_FILE_NAME: NamePattern = NamePattern::anchored(TEST_FILE_NAME_PATTERN);

pub static TEST_FOLDER: NamePattern = NamePattern::anchored(TEST_FOLDER_PATTERN);

pub static TEST_SUPPORT_FOLDERS: LazyLock<FxHashSet<&'static str>> = LazyLock::new(|| {
    ["__mocks__", "testdata", "fixtures", "__fixtures__", "__snapshots__"]
        .into_iter()
        .collect()
});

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

pub fn is_vendored(path: impl AsRef<Path>) -> bool {
    has_directory(path.as_ref(), &VENDORED_DIRECTORIES)
}

pub fn is_cache(path: impl AsRef<Path>) -> bool {
    has_directory(path.as_ref(), &CACHE_DIRECTORIES)
}

pub fn is_test_folder(name: &str) -> bool {
    TEST_FOLDER.is_match(&name.to_lowercase())
}

pub fn holds_test_material(name: &str) -> bool {
    is_test_folder(name) || TEST_SUPPORT_FOLDERS.contains(name.to_lowercase().as_str())
}

pub fn is_test_file(path: impl AsRef<Path>) -> bool {
    let path = path.as_ref();
    TEST_FILE_NAME.is_match(python_name(&path.to_string_lossy()))
        || parent_components(path)
            .into_iter()
            .any(|component| component == OsStr::new(JEST_TEST_FOLDER))
}

pub fn is_test_path(path: impl AsRef<Path>) -> bool {
    let path = path.as_ref();
    let in_test_material = parent_components(path)
        .into_iter()
        .any(|component| component.to_str().is_some_and(holds_test_material));
    in_test_material || is_test_file(path) || python_name(&path.to_string_lossy()) == PYTEST_CONFTEST
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vendored_and_cache_directories_are_detected_in_ancestors_only() {
        for name in [
            "vendor/library.py",
            "a/node_modules/lib/index.js",
            ".venv/lib/site-packages/pkg/mod.py",
            "third_party/code.c",
        ] {
            assert!(is_vendored(name), "{name}");
        }
        for name in ["src/vendor.py", "vendor", "src/main.py"] {
            assert!(!is_vendored(name), "{name}");
        }
        assert!(is_cache("__pycache__/compiled.pyc"));
        assert!(is_cache("pkg/__pycache__/x.pyc"));
        assert!(!is_cache("pkg/cached.py"));
        assert!(!is_cache("__pycache__"));
    }

    #[test]
    fn test_folders_match_full_names_case_insensitively() {
        let folders = "test tests unit-tests e2e testing spec specs __tests__ cypress Test";
        for name in folders.split_whitespace() {
            assert!(is_test_folder(name), "{name}");
        }
        for name in ["contest", "latest", "tests2", "specification", "src"] {
            assert!(!is_test_folder(name), "{name}");
        }
    }

    #[test]
    fn test_support_folders_hold_test_material() {
        let support = "__mocks__ testdata fixtures __fixtures__ __snapshots__ FIXTURES";
        for name in support.split_whitespace() {
            assert!(holds_test_material(name), "{name}");
        }
        assert!(!holds_test_material("src"));
        assert!(!holds_test_material("fixture"));
    }

    #[test]
    fn test_file_names_follow_the_python_patterns() {
        let files = "test_orders.py orders_test.py orders_test.js orders_test.tsx orders.test.ts orders.spec.jsx \
                     orders.cy.mjs";
        for name in files.split_whitespace() {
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
        let paths = "tests/orders.py src/orders/test_orders.py __tests__/orders.js fixtures/data.json conftest.py";
        for name in paths.split_whitespace() {
            assert!(is_test_path(name), "{name}");
        }
        assert!(!is_test_path("src/orders.py"));
        assert!(!is_test_path("src/contest.py"));
    }
}
