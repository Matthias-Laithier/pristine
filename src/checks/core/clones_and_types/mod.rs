pub(crate) mod contract_features;
pub(crate) mod duplicate_types;
pub(crate) mod io;
pub(crate) mod python;
mod python_dump;
pub(crate) mod rust;
pub(crate) mod script;
pub(crate) mod structural;

#[cfg(test)]
pub(crate) mod tests;

pub use duplicate_types::extract_type_facts;
pub use python::clone::{extract_python_clone_blocks, extract_python_clone_blocks_with_tree};
pub use python::structural::{extract_python_blocks, extract_python_structural_blocks};
pub use rust::{extract_rust_blocks, extract_rust_clone_blocks, extract_rust_structural_blocks};
pub use script::clone::extract_script_clone_blocks;
pub use script::structural::{extract_script_blocks, extract_script_structural_blocks};

pub const EXTRACTION_ADVICE: &str = "extract the shared behavior into one function or method that every caller uses";
pub const DEFAULT_ADVICE: &str =
    "parameterize and extract the shared logic into one function or method that every caller uses";
pub const ISOLATED_ADVICE: &str =
    "extract the shared logic into a lower shared module if these isolated features share the same domain";
