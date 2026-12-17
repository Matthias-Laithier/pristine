use serde::{Deserialize, Serialize};

use crate::reports::findings::Finding;

pub type FileSignature = (u64, u64, u64, i128, i128);
pub type CloneBlockRecord = (usize, String);
pub type PythonImportRecord = (usize, usize, String, Vec<String>);
pub type ScriptSpecifierRecord = (String, usize);
pub type ContractHit = (String, String, usize);
pub type CohesionFacts = (String, String);
pub type SingletonFacts = Vec<ScriptSpecifierRecord>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRead {
    pub listed: bool,
    pub digest: String,
    pub signature: Option<FileSignature>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckedOutcome {
    pub findings: Vec<Finding>,
    pub clone_blocks: Vec<CloneBlockRecord>,
    pub py_imports: Vec<PythonImportRecord>,
    pub script_specs: Vec<ScriptSpecifierRecord>,
    pub py_blocks: Vec<CloneBlockRecord>,
    pub structural_blocks: Vec<CloneBlockRecord>,
    pub singleton_facts: Option<SingletonFacts>,
    pub cohesion_facts: Option<CohesionFacts>,
    pub contract_hits: Option<Vec<ContractHit>>,
    pub source_signature: Option<FileSignature>,
}

impl CheckedOutcome {
    pub fn new(findings: Vec<Finding>) -> Self {
        Self {
            findings,
            clone_blocks: Vec::new(),
            py_imports: Vec::new(),
            script_specs: Vec::new(),
            py_blocks: Vec::new(),
            structural_blocks: Vec::new(),
            singleton_facts: None,
            cohesion_facts: None,
            contract_hits: None,
            source_signature: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outcome {
    Checked(CheckedOutcome),
    Unchecked(String),
    Unsupported(String),
    Skipped(String),
}
