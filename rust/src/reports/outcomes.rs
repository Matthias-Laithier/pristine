use serde::{Deserialize, Serialize};

use crate::reports::findings::Finding;

pub type FileSignature = (u64, u64, u64, i128, i128);
pub type CloneBlockRecord = (usize, String);
pub type PythonImportRecord = (usize, usize, String, Vec<String>);
pub type ScriptSpecifierRecord = (String, usize);
pub type ContractHit = (String, String, usize);
pub type CohesionFacts = (String, String);
pub type SingletonFacts = Vec<ScriptSpecifierRecord>;
pub type TypeRecordFact = (String, usize, Vec<String>, Vec<String>);
pub type RustDepFacts = (bool, Vec<String>);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackendRoute {
    pub path: String,
    pub method: Option<String>,
    pub line: usize,
    pub router_key: Option<String>,
    pub branch_path: Vec<(usize, usize)>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RustBackendFacts {
    pub routes: Vec<BackendRoute>,
    pub env_keys: std::collections::BTreeMap<String, (usize, String)>,
    pub has_unresolved_mount: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RustImport {
    pub line: usize,
    pub path: String,
    pub is_mod_decl: bool,
    pub in_test: bool,
}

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
    #[serde(default)]
    pub rust_imports: Vec<RustImport>,
    #[serde(default)]
    pub rust_backend: Option<RustBackendFacts>,
    pub script_specs: Vec<ScriptSpecifierRecord>,
    pub py_blocks: Vec<CloneBlockRecord>,
    pub structural_blocks: Vec<CloneBlockRecord>,
    pub singleton_facts: Option<SingletonFacts>,
    pub cohesion_facts: Option<CohesionFacts>,
    pub contract_hits: Option<Vec<ContractHit>>,
    #[serde(default)]
    pub type_records: Option<Vec<TypeRecordFact>>,
    #[serde(default)]
    pub rust_pure_barrel: Option<bool>,
    #[serde(default)]
    pub rust_inline_tests: Option<bool>,
    #[serde(default)]
    pub rust_dep_facts: Option<RustDepFacts>,
    pub source_signature: Option<FileSignature>,
}

impl CheckedOutcome {
    pub fn new(findings: Vec<Finding>) -> Self {
        Self {
            findings,
            clone_blocks: Vec::new(),
            py_imports: Vec::new(),
            rust_imports: Vec::new(),
            rust_backend: None,
            script_specs: Vec::new(),
            py_blocks: Vec::new(),
            structural_blocks: Vec::new(),
            singleton_facts: None,
            cohesion_facts: None,
            contract_hits: None,
            type_records: None,
            rust_pure_barrel: None,
            rust_inline_tests: None,
            rust_dep_facts: None,
            source_signature: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outcome {
    Checked(Box<CheckedOutcome>),
    Unchecked(String),
    Unsupported(String),
    Skipped(String),
}

impl Outcome {
    pub fn checked(checked: CheckedOutcome) -> Self {
        Self::Checked(Box::new(checked))
    }
}
