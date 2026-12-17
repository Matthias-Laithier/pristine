//! TEST-2: test file placement.
//!
//! Port of `pristine/checks/testing/location_of_tests.py`.

use rustc_hash::FxHashMap;

use crate::checks::definitions::{PathCheck, PathCheckContext};
use crate::files::path_roles::{JEST_TEST_FOLDER, PYTEST_CONFTEST, TEST_FILE_NAME, is_test_folder};
use crate::files::paths::{exists, join_path};
use crate::reports::findings::{Finding, Severity};

const CHECK_ID: &str = "TEST-2";
const SOURCE_SIBLING_TEST_FOLDERS: &[&str] = &["test", "tests"];
const PYTEST_ROOT_MARKERS: &[&str] = &[
    "pyproject.toml",
    "setup.py",
    "setup.cfg",
    "pytest.ini",
    "tox.ini",
    ".git",
];
const MOVE_HINT: &str = "move it into the component's tests/ folder, mirroring the source layout";
const CONFTEST_MESSAGE: &str = "conftest.py sits outside tests/ and is no pytest root conftest";
const LANGUAGE_SUFFIXES: &[&str] = &[
    ".py", ".pyi", ".ts", ".mts", ".cts", ".tsx", ".js", ".jsx", ".mjs", ".cjs",
];

#[derive(Debug, Clone)]
struct Placement {
    has_test_folder: bool,
    in_jest: bool,
    misplaced: Option<String>,
}

fn placement_finding(path: &str, severity: Severity, problem: &str) -> Finding {
    Finding::code(path, 1, CHECK_ID, severity, format!("{problem}; {MOVE_HINT}"))
}

fn sits_in_source_tree(folders: &[&str], test_folder: usize) -> bool {
    let enclosing: Vec<String> = folders[..test_folder]
        .iter()
        .map(|folder| folder.to_lowercase())
        .collect();
    if !enclosing.iter().any(|folder| folder == "src") {
        return false;
    }
    let test_name = folders[test_folder].to_lowercase();
    !(enclosing.last().is_some_and(|folder| folder == "src")
        && SOURCE_SIBLING_TEST_FOLDERS.contains(&test_name.as_str()))
}

fn directory_placement(directory: &str) -> Option<Placement> {
    let folders: Vec<&str> = directory
        .split('/')
        .filter(|folder| !folder.is_empty() && *folder != ".")
        .collect();
    if folders
        .iter()
        .any(|folder| folder.starts_with('.') || folder.eq_ignore_ascii_case("scripts"))
    {
        return None;
    }
    let first = folders.iter().position(|folder| is_test_folder(folder));
    let misplaced = first
        .filter(|index| sits_in_source_tree(&folders, *index))
        .map(|index| folders[index].to_string());
    Some(Placement {
        has_test_folder: first.is_some(),
        in_jest: folders.contains(&JEST_TEST_FOLDER),
        misplaced,
    })
}

fn supported_suffix(suffix: &str) -> bool {
    LANGUAGE_SUFFIXES.iter().any(|known| known.eq_ignore_ascii_case(suffix))
}

fn location_finding(path: &str, directories: &mut FxHashMap<String, Option<Placement>>) -> Option<Finding> {
    let slash = path.rfind('/');
    let name = slash.map_or(path, |index| &path[index + 1..]);
    let candidate = name == PYTEST_CONFTEST || path.contains(JEST_TEST_FOLDER) || TEST_FILE_NAME.is_match(name);
    if !candidate {
        return None;
    }
    let dot = name.rfind('.')?;
    if dot == 0 || !supported_suffix(&name[dot..]) {
        return None;
    }
    let directory = match slash {
        Some(0) => "/",
        Some(index) => &path[..index],
        None => "",
    };
    let placement = directories
        .entry(directory.to_string())
        .or_insert_with(|| directory_placement(directory));
    let placement = placement.as_ref()?;
    if name == PYTEST_CONFTEST {
        let is_root = placement.has_test_folder
            || PYTEST_ROOT_MARKERS
                .iter()
                .any(|marker| exists(join_path(directory, marker)));
        return (!is_root).then(|| placement_finding(path, Severity::Warning, CONFTEST_MESSAGE));
    }
    if !placement.in_jest && !TEST_FILE_NAME.is_match(name) {
        return None;
    }
    if !placement.has_test_folder {
        return Some(placement_finding(
            path,
            Severity::Error,
            "test file sits beside source, outside any tests/ folder",
        ));
    }
    placement.misplaced.as_ref().map(|misplaced| {
        placement_finding(
            path,
            Severity::Warning,
            &format!("test folder '{misplaced}' sits inside src/"),
        )
    })
}

pub fn check_test_location(context: &PathCheckContext<'_>) -> Vec<Finding> {
    let mut directories: FxHashMap<String, Option<Placement>> = FxHashMap::default();
    context
        .files
        .iter()
        .filter_map(|path| location_finding(path, &mut directories))
        .collect()
}

pub const CHECK: PathCheck = PathCheck {
    check_id: CHECK_ID,
    title: "Test Placement",
    summary: "Python, JavaScript/JSX and TypeScript/TSX test files outside a dedicated test folder such as tests/, test/, or spec/.",
    run: check_test_location,
};

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::reports::outcomes::Outcome;

    struct TempTree {
        root: PathBuf,
    }

    impl TempTree {
        fn new(label: &str) -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let root = std::env::temp_dir().join(format!(
                "pristine-suite-a-test-location-{}-{label}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&root).expect("create temp tree");
            Self { root }
        }

        fn write(&self, path: &str, text: &str) {
            let target = self.root.join(path);
            std::fs::create_dir_all(target.parent().expect("file parent")).expect("create parent");
            std::fs::write(target, text).expect("write fixture");
        }

        fn path(&self, path: &str) -> String {
            self.root.join(path).to_string_lossy().into_owned()
        }
    }

    impl Drop for TempTree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn run(paths: &[&str]) -> Vec<(usize, Severity)> {
        let files: Vec<String> = paths.iter().map(|path| (*path).to_string()).collect();
        let outcomes: FxHashMap<String, Outcome> = FxHashMap::default();
        let context = PathCheckContext {
            files: &files,
            outcomes: &outcomes,
            graph_files: None,
        };
        check_test_location(&context)
            .into_iter()
            .map(|finding| (finding.line, finding.severity))
            .collect()
    }

    #[test]
    fn test_file_location_matches_expected_placements() {
        let cases: &[(&str, &[(usize, Severity)])] = &[
            ("backend/src/test_invoice.py", &[(1, Severity::Error)]),
            ("backend/src/invoice_test.py", &[(1, Severity::Error)]),
            ("frontend/src/InvoiceList.test.jsx", &[(1, Severity::Error)]),
            ("frontend/src/invoice.spec.ts", &[(1, Severity::Error)]),
            ("frontend/src/invoice.cy.ts", &[(1, Severity::Error)]),
            ("frontend/cypress/unit/invoice.cy.ts", &[]),
            ("backend/src/invoice_test.ts", &[(1, Severity::Error)]),
            ("backend/test_generation/test_invoice.py", &[(1, Severity::Error)]),
            ("backend/tests/payments/test_invoice.py", &[]),
            ("frontend/test/InvoiceList.test.jsx", &[]),
            ("backend/integration_tests/test_invoice.py", &[]),
            ("service/src/test/java/invoice.spec.ts", &[]),
            ("backend/src/payments/tests/test_invoice.py", &[(1, Severity::Warning)]),
            ("backend/scripts/test_connection.py", &[]),
        ];
        for (path, expected) in cases {
            assert_eq!(&run(&[path])[..], *expected, "{path}");
        }
    }

    #[test]
    fn jest_folder_inside_source_is_a_warning() {
        assert_eq!(
            run(&["frontend/src/components/__tests__/fixtures.ts"]),
            [(1, Severity::Warning)]
        );
    }

    #[test]
    fn conftest_placement_uses_test_folders_and_root_markers() {
        let tree = TempTree::new("conftest");
        tree.write("backend/pyproject.toml", "[project]\nname = 'billing'\n");
        assert!(run(&[&tree.path("backend/conftest.py")]).is_empty());
        assert!(run(&[&tree.path("backend/tests/conftest.py")]).is_empty());

        let warning = run(&[&tree.path("backend/src/conftest.py")]);
        assert_eq!(warning, [(1, Severity::Warning)]);
    }
}
