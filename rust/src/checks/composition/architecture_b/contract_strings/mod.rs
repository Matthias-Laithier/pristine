mod literals;
mod rust;

use tree_sitter::Tree;

use crate::reports::outcomes::ContractHit;

pub use literals::{CHECK_ID, extract_contract_hits};
pub(crate) use literals::{MIN_DUPLICATE_FILES, is_eligible};

pub(crate) fn extract_rust_contract_hits_with_tree(path: &str, text: &str, tree: &Tree) -> Vec<ContractHit> {
    if !is_eligible(path) {
        return Vec::new();
    }
    rust::extract_with_tree(text, tree)
}
