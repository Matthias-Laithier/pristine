mod common;
mod python_pitfalls;
pub(crate) mod rust_safety;
mod script_pitfalls;
mod tenacity;
mod tenacity_policies;

#[cfg(test)]
mod tests;

use crate::checks::definitions::FileCheck;

pub const FILE_CHECKS: &[FileCheck] = &[
    tenacity::CHECK,
    script_pitfalls::CHECK,
    python_pitfalls::CHECK,
    rust_safety::CHECK,
];
