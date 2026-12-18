use crate::checks::definitions::{PathCheck, PathCheckContext};
use crate::files::path_roles::{JEST_TEST_FOLDER, PYTEST_CONFTEST, TEST_FILE_NAME, is_test_folder};
use crate::files::paths::{exists, join_path};
use crate::reports::findings::{Finding, Severity};
use rustc_hash::FxHashMap;
#[cfg(test)]
mod tests;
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
const BESIDE_SOURCE_MESSAGE: &str = "test file sits beside source, outside any tests/ folder";
const SRC_TEST_FOLDER: &str = "src";
const SCRIPTS_FOLDER: &str = "scripts";
const LANGUAGE_SUFFIXES: &[&str] = &[
    ".py", ".pyi", ".ts", ".mts", ".cts", ".tsx", ".js", ".jsx", ".mjs", ".cjs",
];
pub const CHECK: PathCheck = PathCheck {
    check_id: CHECK_ID,
    title: "Test Placement",
    summary: "Python, JavaScript/JSX and TypeScript/TSX test files outside a dedicated test folder such as tests/, test/, or spec/.",
    run: check_test_location,
};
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
    let enclosing = &folders[..test_folder];
    if !enclosing
        .iter()
        .any(|folder| folder.eq_ignore_ascii_case(SRC_TEST_FOLDER))
    {
        return false;
    }
    let source_sibling = enclosing
        .last()
        .is_some_and(|folder| folder.eq_ignore_ascii_case(SRC_TEST_FOLDER))
        && SOURCE_SIBLING_TEST_FOLDERS
            .iter()
            .any(|name| folders[test_folder].eq_ignore_ascii_case(name));
    !source_sibling
}
fn directory_placement(directory: &str) -> Option<Placement> {
    let folders: Vec<&str> = directory
        .split('/')
        .filter(|folder| !folder.is_empty() && *folder != ".")
        .collect();
    let skipped = folders
        .iter()
        .any(|folder| folder.starts_with('.') || folder.eq_ignore_ascii_case(SCRIPTS_FOLDER));
    if skipped {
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
fn is_candidate(name: &str, path: &str) -> bool {
    name == PYTEST_CONFTEST || path.contains(JEST_TEST_FOLDER) || TEST_FILE_NAME.is_match(name)
}
fn directory_of(path: &str, slash: Option<usize>) -> &str {
    slash.map_or("", |index| if index == 0 { "/" } else { &path[..index] })
}
fn conftest_finding(path: &str, directory: &str, placement: &Placement) -> Option<Finding> {
    let is_root = placement.has_test_folder
        || PYTEST_ROOT_MARKERS
            .iter()
            .any(|marker| exists(join_path(directory, marker)));
    (!is_root).then(|| placement_finding(path, Severity::Warning, CONFTEST_MESSAGE))
}
fn test_folder_finding(path: &str, name: &str, placement: &Placement) -> Option<Finding> {
    if !placement.in_jest && !TEST_FILE_NAME.is_match(name) {
        return None;
    }
    if !placement.has_test_folder {
        return Some(placement_finding(path, Severity::Error, BESIDE_SOURCE_MESSAGE));
    }
    placement.misplaced.as_ref().map(|misplaced| {
        placement_finding(
            path,
            Severity::Warning,
            &format!("test folder '{misplaced}' sits inside src/"),
        )
    })
}
fn location_finding(path: &str, directories: &mut FxHashMap<String, Option<Placement>>) -> Option<Finding> {
    let slash = path.rfind('/');
    let name = slash.map_or(path, |index| &path[index + 1..]);
    if !is_candidate(name, path) {
        return None;
    }
    let dot = name.rfind('.')?;
    if dot == 0 || !supported_suffix(&name[dot..]) {
        return None;
    }
    let directory = directory_of(path, slash);
    let placement = directories
        .entry(directory.to_string())
        .or_insert_with(|| directory_placement(directory));
    let placement = placement.as_ref()?;
    if name == PYTEST_CONFTEST {
        return conftest_finding(path, directory, placement);
    }
    test_folder_finding(path, name, placement)
}
pub fn check_test_location(context: &PathCheckContext<'_>) -> Vec<Finding> {
    let mut directories: FxHashMap<String, Option<Placement>> = FxHashMap::default();
    context
        .files
        .iter()
        .filter_map(|path| location_finding(path, &mut directories))
        .collect()
}
