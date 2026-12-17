//! Checkers for hardcoded values and global state.

pub mod global_mutation;
pub mod model_settings_literals;
pub mod naive_datetimes;
pub mod support;
pub mod type_escapes;

#[cfg(test)]
mod tests;

use crate::checks::definitions::FileCheck;

pub const FILE_CHECKS: &[FileCheck] = &[
    global_mutation::CHECK,
    model_settings_literals::CHECK,
    type_escapes::CHECK,
    naive_datetimes::CHECK,
];
