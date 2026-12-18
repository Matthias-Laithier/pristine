mod classes;
mod direction;
mod paths;
mod runtime;
mod support;

use super::{FILE_CHECKS, PATH_CHECKS};
use crate::checks::definitions::CheckLanguages;

#[test]
fn exports_all_eight_checks_with_expected_languages() {
    let file_ids: Vec<_> = FILE_CHECKS.iter().map(|check| check.check_id).collect();
    assert_eq!(file_ids, ["DEP-1", "DEP-2", "DEP-4", "DEP-5", "SAFE-11"]);
    assert_eq!(FILE_CHECKS[2].languages, CheckLanguages::ScriptOnly);
    assert!(
        FILE_CHECKS
            .iter()
            .enumerate()
            .all(|(index, check)| index == 2 || check.languages == CheckLanguages::All)
    );
    let path_ids: Vec<_> = PATH_CHECKS.iter().map(|check| check.check_id).collect();
    assert_eq!(path_ids, ["DEP-3", "DEP-6", "SAFE-12"]);
}
