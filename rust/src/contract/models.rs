use std::error::Error;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractError {
    pub path: String,
    pub message: String,
}

impl ContractError {
    pub fn new(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for ContractError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl Error for ContractError {}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct BoundaryRule {
    pub source: String,
    pub forbid: Vec<String>,
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct ForbiddenImportRule {
    pub module: String,
    pub reason: String,
    pub allow_in: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct OwnershipRule {
    pub only_in: Vec<String>,
    pub calls: Vec<String>,
    pub imports: Vec<String>,
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct Contract {
    pub source_path: Option<String>,
    pub root_dir: Option<String>,
    pub exclude: Vec<String>,
    pub service_dirs: Vec<String>,
    pub layers: Vec<String>,
    pub isolated: Vec<String>,
    pub boundaries: Vec<BoundaryRule>,
    pub forbidden_imports: Vec<ForbiddenImportRule>,
    pub path_files: Vec<String>,
    pub entrypoints: Vec<String>,
    pub ownership: Vec<OwnershipRule>,
}

impl Contract {
    pub fn has_architecture_rules(&self) -> bool {
        !(self.layers.is_empty()
            && self.isolated.is_empty()
            && self.boundaries.is_empty()
            && self.forbidden_imports.is_empty()
            && self.ownership.is_empty())
    }
}

pub type RepoContract = Contract;
