//! Clone and duplicate-type path checks.
//!
//! Faithful port of the Python `function_clones` (STR-10),
//! `structural_clones` (STR-22), and `duplicate_types` (STR-23) checks.

mod compared;
mod contract_features;
mod duplicate_types;
mod function_clones;
mod io;
mod python_clone;
mod python_dump;
mod python_structural;
mod script_clone;
mod script_shapes;
mod script_structural;
mod structural;
mod structural_clones;

use crate::checks::definitions::PathCheck;

pub use python_clone::{extract_python_clone_blocks, extract_python_clone_blocks_with_tree};
pub use python_structural::extract_python_structural_blocks;
pub use script_clone::extract_script_clone_blocks;
pub use script_structural::extract_script_structural_blocks;

pub const PATH_CHECKS: &[PathCheck] = &[function_clones::CHECK, structural_clones::CHECK, duplicate_types::CHECK];

#[cfg(test)]
mod check_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_the_three_clone_and_type_checks() {
        let ids: Vec<&str> = PATH_CHECKS.iter().map(|check| check.check_id).collect();
        assert_eq!(ids, ["STR-10", "STR-22", "STR-23"]);
        assert_eq!(PATH_CHECKS[0].title, "Identical Function Bodies");
        assert_eq!(PATH_CHECKS[1].title, "Structural Function Clones");
        assert_eq!(PATH_CHECKS[2].title, "Duplicate Type and Model Definitions");
    }
}
