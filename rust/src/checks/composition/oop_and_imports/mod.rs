mod concrete_inheritance;
mod directory_direction;
mod edited_migrations;
mod export_contract;
mod import_cycles;
mod import_time_work;
mod parameter_mutation;
mod stateless_classes;
#[cfg(test)]
mod test_support;

use crate::checks::definitions::{FileCheck, PathCheck};

pub const FILE_CHECKS: &[FileCheck] = &[
    concrete_inheritance::CHECK,
    stateless_classes::CHECK,
    export_contract::CHECK,
    import_time_work::CHECK,
    parameter_mutation::CHECK,
];
pub const PATH_CHECKS: &[PathCheck] = &[
    import_cycles::CHECK,
    directory_direction::CHECK,
    edited_migrations::CHECK,
];

#[cfg(test)]
mod tests {
    use super::*;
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
}
