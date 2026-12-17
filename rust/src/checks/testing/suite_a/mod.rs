mod dependent_oracles;
mod model_clients;
mod nondeterministic;
mod oracles_script;
mod private_access;
mod script_scopes;
mod test_location;
mod timers;

use crate::checks::definitions::{FileCheck, PathCheck};

pub const FILE_CHECKS: &[FileCheck] = &[
    private_access::CHECK,
    nondeterministic::CHECK,
    dependent_oracles::CHECK,
    model_clients::CHECK,
];
pub const PATH_CHECKS: &[PathCheck] = &[test_location::CHECK];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_expected_metadata() {
        let ids: Vec<_> = FILE_CHECKS.iter().map(|check| check.check_id).collect();
        assert_eq!(ids, ["TEST-1", "TEST-3", "TEST-4", "TEST-5"]);
        let path_ids: Vec<_> = PATH_CHECKS.iter().map(|check| check.check_id).collect();
        assert_eq!(path_ids, ["TEST-2"]);
    }
}
