mod common;
mod python_pitfalls;
mod script_pitfalls;
mod tenacity_bounds;

#[cfg(test)]
mod tests;

use crate::checks::definitions::FileCheck;

pub const FILE_CHECKS: &[FileCheck] = &[tenacity_bounds::CHECK, script_pitfalls::CHECK, python_pitfalls::CHECK];
