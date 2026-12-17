use crate::checks::definitions::FileCheck;

pub mod comments;
pub mod dispatch_chains;
pub mod empty_bodies;
pub mod file_size;
pub mod function_size;
pub mod greppable_names;
pub mod nested_components;
pub mod nesting;

pub const FILE_CHECKS: &[FileCheck] = &[
    file_size::CHECK,
    function_size::CHECK,
    nesting::CHECK,
    comments::CHECK,
    dispatch_chains::CHECK,
    greppable_names::CHECK,
    nested_components::CHECK,
    empty_bodies::CHECK,
];

#[cfg(test)]
mod tests;
