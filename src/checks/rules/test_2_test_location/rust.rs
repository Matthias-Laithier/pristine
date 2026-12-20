use crate::files::path_roles::{JEST_TEST_FOLDER, TEST_FILE_NAME, is_test_folder};
use crate::reports::findings::{Finding, Severity};

use super::{CHECK_ID, SCRIPTS_FOLDER, SRC_TEST_FOLDER};

const RUST_MOVE_HINT: &str = "move it into tests/ or a #[cfg(test)] module under src/";
const CARGO_NON_TEST_TARGET_FOLDERS: &[&str] = &["benches", "examples"];

fn rust_finding(path: &str, severity: Severity, problem: &str) -> Finding {
    Finding::code(path, 1, CHECK_ID, severity, format!("{problem}; {RUST_MOVE_HINT}"))
}

fn is_directly_in_src_bin(folders: &[&str]) -> bool {
    folders.len() >= 2
        && folders[folders.len() - 2].eq_ignore_ascii_case(SRC_TEST_FOLDER)
        && folders[folders.len() - 1].eq_ignore_ascii_case("bin")
}

fn is_in_cargo_scope(folders: &[&str]) -> bool {
    folders.iter().any(|folder| {
        folder.eq_ignore_ascii_case(SRC_TEST_FOLDER)
            || is_test_folder(folder)
            || CARGO_NON_TEST_TARGET_FOLDERS
                .iter()
                .any(|target| folder.eq_ignore_ascii_case(target))
    })
}

fn rust_directory_folders(directory: &str) -> Option<Vec<&str>> {
    let folders: Vec<&str> = directory
        .split('/')
        .filter(|folder| !folder.is_empty() && *folder != ".")
        .collect();
    let skipped = folders
        .iter()
        .any(|folder| folder.starts_with('.') || folder.eq_ignore_ascii_case(SCRIPTS_FOLDER));
    (!skipped).then_some(folders)
}

pub(super) fn rust_location_finding(path: &str, name: &str, directory: &str) -> Option<Finding> {
    let folders = rust_directory_folders(directory)?;
    if folders.contains(&JEST_TEST_FOLDER) {
        return Some(rust_finding(
            path,
            Severity::Warning,
            &format!("Rust test file sits inside non-Cargo '{JEST_TEST_FOLDER}' folder"),
        ));
    }
    if !TEST_FILE_NAME.is_match(name) {
        return None;
    }
    if is_directly_in_src_bin(&folders) {
        return Some(rust_finding(
            path,
            Severity::Error,
            "Rust test file sits directly in src/bin/, which Cargo compiles as a binary target",
        ));
    }
    (!is_in_cargo_scope(&folders)).then(|| {
        rust_finding(
            path,
            Severity::Error,
            "Rust test file sits outside src/ and tests/, so Cargo does not compile it as a module or integration test",
        )
    })
}
