pub(crate) mod contract;

#[cfg(test)]
use crate::checks::definitions::CheckLanguages::{self, All, PythonAndRust, PythonOnly};
#[cfg(test)]
use crate::checks::registry::file_checks;

#[cfg(test)]
const EXPECTED_METADATA: [(&str, &str, CheckLanguages); 9] = [
    ("STR-20", "Empty __init__.py", PythonOnly),
    ("STR-24", "Unimplemented Production Stubs and Placeholders", All),
    ("STR-25", "Code Golf and Artificial Compression", All),
    ("STR-26", "Banned Python Match Statements", PythonOnly),
    ("STR-27", "Banned Python __all__", PythonOnly),
    ("STR-28", "Redundant Import Aliases", PythonAndRust),
    ("STR-29", "Re-Export Barrel Modules", PythonAndRust),
    ("STR-30", "Formatter and Linter Bypasses", PythonAndRust),
    ("STR-31", "Encoded Data Structures", PythonAndRust),
];

#[cfg(test)]
#[test]
fn metadata_matches_the_ported_checks() {
    let actual: Vec<_> = EXPECTED_METADATA
        .iter()
        .map(|&(id, _, _)| {
            let check = file_checks()
                .iter()
                .copied()
                .find(|check| check.check_id == id)
                .expect("registered check");
            (check.check_id, check.title, check.languages)
        })
        .collect();
    assert_eq!(actual.as_slice(), EXPECTED_METADATA.as_slice());
}
