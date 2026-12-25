mod attr_meta;
mod bindings;
mod check;
mod dependencies;
mod exemptions;
mod python;
mod references;
#[cfg(test)]
mod tests;

use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;

pub const CHECK: FileCheck = FileCheck {
    check_id: "STR-5",
    anchor: FindingScope::Line,
    title: "Global Placement",
    summary: concat!(
        "Module-level variables and constants below the first function or class. Values beside their dependencies, ",
        "dunder metadata and Python type aliases are allowed. Rust checks top-level const and static items below ",
        "functions or type definitions, excluding test-only declarations."
    ),
    languages: CheckLanguages::All,
    run: check::check_global_placement,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/globals.rs",
    "fn run() -> usize { LIMIT }\nconst LIMIT: usize = 8;\n",
));
