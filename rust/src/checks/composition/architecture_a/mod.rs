macro_rules! string_list {
    ($($value:literal =>),* $(,)?) => {
        &[$($value),*]
    };
}
#[cfg(test)]
macro_rules! fixtures {
    ($($path:literal => $source:expr),* $(,)?) => {
        &[$(($path, $source)),*]
    };
}
mod bundle_hygiene;
mod common;
mod contract_boundaries;
mod coupling_budgets;
mod facade_boundaries;
mod singleton_resources;
#[cfg(test)]
mod test_support;
use crate::checks::definitions::{FileCheck, PathCheck};
pub use singleton_resources::extract_singleton_facts_from_parsed;
pub const FILE_CHECKS: &[FileCheck] = &[bundle_hygiene::CHECK];
pub const PATH_CHECKS: &[PathCheck] = &[
    contract_boundaries::CHECK,
    facade_boundaries::CHECK,
    coupling_budgets::CHECK,
    singleton_resources::CHECK,
];
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exports_expected_check_metadata() {
        let file_ids: Vec<_> = FILE_CHECKS.iter().map(|check| check.check_id).collect();
        assert_eq!(file_ids, ["DEP-11"]);
        let path_ids: Vec<_> = PATH_CHECKS.iter().map(|check| check.check_id).collect();
        assert_eq!(path_ids, ["DEP-7", "DEP-8", "DEP-9", "DEP-10"]);
        assert_eq!(PATH_CHECKS[0].title, "Repository Architecture Contract");
        assert_eq!(PATH_CHECKS[1].title, "Public Facade and Private Internal Boundaries");
        assert_eq!(PATH_CHECKS[2].title, "Module Fan-Out and Unstable Hubs");
        assert_eq!(PATH_CHECKS[3].title, "Duplicate Singleton Resource Construction");
        assert!(FILE_CHECKS[0].summary.starts_with("Mega-barrel namespace imports"));
        assert!(
            PATH_CHECKS[3]
                .summary
                .starts_with("Detects heavyweight singleton resources")
        );
    }
}
