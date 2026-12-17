mod asset_location;
mod clusters;
mod common;
mod feature_cohesion;
mod global_placement;
mod layout;
mod module_cohesion;
mod module_gravity;
mod path_ownership;
mod script_clusters;
mod service_location;

use crate::checks::definitions::{FileCheck, PathCheck};

pub use module_cohesion::{extract_cohesion_facts, extract_cohesion_facts_with_tree};

pub const FILE_CHECKS: &[FileCheck] = &[global_placement::CHECK, service_location::CHECK, path_ownership::CHECK];
pub const PATH_CHECKS: &[PathCheck] = &[
    asset_location::CHECK,
    layout::CHECK,
    feature_cohesion::CHECK,
    module_gravity::CHECK,
    module_cohesion::CHECK,
];
