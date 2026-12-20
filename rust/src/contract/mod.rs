use std::path::Path;

mod cache;
mod glob;
mod models;
mod paths;
mod schema;

use cache::contract_in_directory;
use paths::{current_dir, directory_anchor, path_text, realpath, relative_to};

pub use cache::{CONTRACT_FILE, PYPROJECT_FILE};
pub use glob::{cwd_exclude_patterns, matches_glob};
pub use schema::{
    BoundaryRule, Contract, ContractError, ForbiddenImportRule, OwnershipRule, RepoContract, parse_contract,
};

pub fn load_contract(start: Option<&Path>) -> Result<Contract, ContractError> {
    let current = path_text(&current_dir());
    let start = realpath(start.unwrap_or_else(|| Path::new(".")));
    for directory in directory_anchor(&start).ancestors() {
        if let Some(contract) = contract_in_directory(directory, &current)? {
            return Ok(contract);
        }
        if directory.join(".git").exists() {
            break;
        }
    }
    Ok(Contract::default())
}

pub fn contract_relative(path: &str, root_dir: Option<&str>) -> String {
    let Some(root_dir) = root_dir else {
        return path.to_string();
    };
    relative_to(&path_text(&realpath(Path::new(path))), root_dir)
}

#[cfg(test)]
#[path = "tests/loading.rs"]
mod tests;
