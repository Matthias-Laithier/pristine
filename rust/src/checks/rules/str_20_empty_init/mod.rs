#[cfg(test)]
mod tests;

use crate::checks::core::readability_python::contract::{children, finding, is_python_init, migration_exempt};
use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::ParsedFile;

const INIT_MESSAGE: &str = "__init__.py must be empty; move definitions and re-exports to named modules";

pub const CHECK: FileCheck = FileCheck {
    check_id: "STR-20",
    anchor: FindingScope::Line,
    title: "Empty __init__.py",
    summary: "Python __init__.py files containing any statement. Tests and migration directories are exempt.",
    languages: CheckLanguages::PythonOnly,
    run: check_init_files,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = None;

fn check_init_files(parsed: &ParsedFile) -> Vec<Finding> {
    if !is_python_init(parsed) || parsed.is_test || migration_exempt(parsed) {
        return Vec::new();
    }
    children(parsed.root())
        .into_iter()
        .filter(|node| node.kind() != "comment")
        .map(|node| finding(parsed, node, "STR-20", Severity::Error, INIT_MESSAGE))
        .collect()
}
