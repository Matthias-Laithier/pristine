mod assets;
mod cohesion;
mod common;
mod globals;
mod gravity;
mod layout;
mod path_ownership;
mod services;
#[cfg(test)]
pub(crate) mod test_support;

use crate::checks::definitions::{FileCheck, PathCheck};

pub use cohesion::{
    extract_cohesion_facts, extract_cohesion_facts_with_script_specs, extract_cohesion_facts_with_tree,
};

pub const FILE_CHECKS: &[FileCheck] = &[globals::CHECK, services::CHECK, path_ownership::CHECK];
pub const PATH_CHECKS: &[PathCheck] = &[
    assets::CHECK,
    layout::CHECK,
    cohesion::feature::CHECK,
    gravity::CHECK,
    cohesion::module::CHECK,
];
