mod classes;
mod import_time_work;
mod parameter_mutation;
mod path_checks;
#[cfg(test)]
mod tests;

use crate::checks::definitions::{FileCheck, PathCheck};

pub const FILE_CHECKS: &[FileCheck] = &[
    classes::concrete::CHECK,
    classes::stateless::CHECK,
    path_checks::imports::EXPORT_CHECK,
    import_time_work::CHECK,
    parameter_mutation::CHECK,
];
pub const PATH_CHECKS: &[PathCheck] = &[
    path_checks::imports::CYCLE_CHECK,
    path_checks::direction::CHECK,
    path_checks::migrations::CHECK,
];
