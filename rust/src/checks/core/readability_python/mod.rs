mod bypasses;
mod code_golf;
mod contract;
mod dunder_all;
mod encoded_data;
mod python_stubs;
mod simple;
mod stubs;
#[cfg(test)]
mod tests;
use crate::checks::definitions::FileCheck;
pub const FILE_CHECKS: &[FileCheck] = &[
    simple::INIT_FILES,
    stubs::PRODUCTION_STUBS,
    code_golf::CODE_GOLF,
    simple::BANNED_MATCH,
    simple::BANNED_DUNDER_ALL,
    simple::REDUNDANT_IMPORT_ALIASES,
    simple::REEXPORT_BARRELS,
    simple::BYPASSES,
    encoded_data::ENCODED_DATA,
];
#[cfg(test)]
use crate::checks::definitions::CheckLanguages::{self, All, PythonOnly};
#[cfg(test)]
const EXPECTED_METADATA: [(&str, &str, CheckLanguages); 9] = [
    ("STR-20", "Empty __init__.py", PythonOnly),
    ("STR-24", "Unimplemented Production Stubs and Placeholders", All),
    ("STR-25", "Code Golf and Artificial Compression", All),
    ("STR-26", "Banned Python Match Statements", PythonOnly),
    ("STR-27", "Banned Python __all__", PythonOnly),
    ("STR-28", "Redundant Python Import Aliases", PythonOnly),
    ("STR-29", "Python Re-Export Barrel Modules", PythonOnly),
    ("STR-30", "Python Formatter and Linter Bypasses", All),
    ("STR-31", "Encoded Python Data Structures", PythonOnly),
];
#[cfg(test)]
#[test]
fn metadata_matches_the_ported_checks() {
    let actual: Vec<_> = FILE_CHECKS
        .iter()
        .map(|check| (check.check_id, check.title, check.languages))
        .collect();
    assert_eq!(actual.as_slice(), EXPECTED_METADATA.as_slice());
}
