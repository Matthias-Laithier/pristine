#[cfg(test)]
use crate::checks::definitions::CheckLanguages::{self, All, PythonOnly, ScriptOnly};
use crate::checks::definitions::FileCheck;

pub mod comments;
pub mod definitions;
pub mod dispatch_chains;
mod dispatch_subjects;
pub mod greppable_names;
pub mod nesting;
pub mod size;

pub const FILE_CHECKS: &[FileCheck] = &[
    size::FILE_CHECK,
    size::FUNCTION_CHECK,
    nesting::CHECK,
    comments::CHECK,
    dispatch_chains::CHECK,
    greppable_names::CHECK,
    definitions::COMPONENTS_CHECK,
    definitions::EMPTY_BODIES_CHECK,
];

#[cfg(test)]
const EXPECTED_METADATA: [(&str, &str, CheckLanguages); 8] = [
    ("STR-1", "File Size", All),
    ("STR-2", "Function Size", All),
    ("STR-3", "Nesting Depth", All),
    ("STR-4", "No Comments Except Machine-Read Text", All),
    ("STR-8", "Value Dispatch", All),
    ("STR-11", "Dynamic Names and Wildcard Imports", All),
    ("STR-13", "Nested React Components", ScriptOnly),
    ("STR-21", "No Empty Class or Function Bodies", PythonOnly),
];

#[cfg(test)]
mod tests;

#[cfg(test)]
#[test]
fn check_metadata_matches_the_ported_checks() {
    let actual: Vec<_> = FILE_CHECKS
        .iter()
        .map(|check| (check.check_id, check.title, check.languages))
        .collect();
    assert_eq!(actual.as_slice(), EXPECTED_METADATA.as_slice());
}
