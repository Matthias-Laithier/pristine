use std::fs;

use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

use crate::files::paths::FileStat;
use crate::reports::findings::Finding;
use crate::reports::outcomes::{
    CheckedOutcome, CloneBlockRecord, CohesionFacts, ContractHit, FileSignature, Outcome, PythonImportRecord,
    RustImport, ScriptSpecifierRecord, SingletonFacts, TypeRecordFact,
};

pub type FactsMap = FxHashMap<String, CheckedFacts>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatSignature {
    pub dev: u64,
    pub ino: u64,
    pub size: u64,
    pub mtime_ns: i128,
    pub ctime_ns: i128,
}

impl StatSignature {
    pub(super) fn from_metadata(metadata: &fs::Metadata) -> Self {
        Self::from_file_stat(&FileStat::from_metadata(metadata))
    }

    pub(super) fn from_file_stat(stat: &FileStat) -> Self {
        let (dev, ino, size, mtime_ns, ctime_ns) = stat.signature();
        Self {
            dev,
            ino,
            size,
            mtime_ns,
            ctime_ns,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheKey {
    pub path: String,
    pub contract_hash: [u8; 32],
    pub signature: StatSignature,
    pub content_hash: [u8; 32],
    pub toolchain_fingerprint: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheEntry {
    pub key: CacheKey,
    pub light: LightOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum LightOutcome {
    Checked(Vec<Finding>),
    Unchecked(String),
    Unsupported(String),
    Skipped(String),
}

impl LightOutcome {
    pub(super) fn restore(&self, facts: Option<&CheckedFacts>) -> Outcome {
        match self {
            Self::Checked(findings) => {
                let mut checked = CheckedOutcome::new(findings.clone());
                if let Some(facts) = facts {
                    facts.apply(&mut checked);
                }
                Outcome::checked(checked)
            }
            Self::Unchecked(reason) => Outcome::Unchecked(reason.clone()),
            Self::Unsupported(reason) => Outcome::Unsupported(reason.clone()),
            Self::Skipped(reason) => Outcome::Skipped(reason.clone()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckedFacts {
    pub clone_blocks: Vec<CloneBlockRecord>,
    pub py_imports: Vec<PythonImportRecord>,
    pub rust_imports: Vec<RustImport>,
    pub script_specs: Vec<ScriptSpecifierRecord>,
    pub py_blocks: Vec<CloneBlockRecord>,
    pub structural_blocks: Vec<CloneBlockRecord>,
    pub singleton_facts: Option<SingletonFacts>,
    pub cohesion_facts: Option<CohesionFacts>,
    pub contract_hits: Option<Vec<ContractHit>>,
    pub type_records: Option<Vec<TypeRecordFact>>,
    pub source_signature: Option<FileSignature>,
}

impl CheckedFacts {
    fn take(checked: &mut CheckedOutcome) -> Self {
        Self {
            clone_blocks: std::mem::take(&mut checked.clone_blocks),
            py_imports: std::mem::take(&mut checked.py_imports),
            rust_imports: std::mem::take(&mut checked.rust_imports),
            script_specs: std::mem::take(&mut checked.script_specs),
            py_blocks: std::mem::take(&mut checked.py_blocks),
            structural_blocks: std::mem::take(&mut checked.structural_blocks),
            singleton_facts: checked.singleton_facts.take(),
            cohesion_facts: checked.cohesion_facts.take(),
            contract_hits: checked.contract_hits.take(),
            type_records: checked.type_records.take(),
            source_signature: checked.source_signature.take(),
        }
    }

    pub(super) fn apply(&self, checked: &mut CheckedOutcome) {
        checked.clone_blocks.clone_from(&self.clone_blocks);
        checked.py_imports.clone_from(&self.py_imports);
        checked.rust_imports.clone_from(&self.rust_imports);
        checked.script_specs.clone_from(&self.script_specs);
        checked.py_blocks.clone_from(&self.py_blocks);
        checked.structural_blocks.clone_from(&self.structural_blocks);
        checked.singleton_facts.clone_from(&self.singleton_facts);
        checked.cohesion_facts.clone_from(&self.cohesion_facts);
        checked.contract_hits.clone_from(&self.contract_hits);
        checked.type_records.clone_from(&self.type_records);
        checked.source_signature = self.source_signature;
    }
}

pub(super) fn split(outcome: Outcome) -> (LightOutcome, Option<CheckedFacts>) {
    match outcome {
        Outcome::Checked(mut checked) => {
            let findings = std::mem::take(&mut checked.findings);
            let facts = CheckedFacts::take(&mut checked);
            (LightOutcome::Checked(findings), Some(facts))
        }
        Outcome::Unchecked(reason) => (LightOutcome::Unchecked(reason), None),
        Outcome::Unsupported(reason) => (LightOutcome::Unsupported(reason), None),
        Outcome::Skipped(reason) => (LightOutcome::Skipped(reason), None),
    }
}
