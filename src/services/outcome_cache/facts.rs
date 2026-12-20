use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

use crate::reports::outcomes::{
    CheckedOutcome, CloneBlockRecord, CohesionFacts, ContractHit, FileSignature, PythonImportRecord, RustBackendFacts,
    RustDepFacts, RustImport, ScriptSpecifierRecord, SingletonFacts, TypeRecordFact,
};

pub type FactsMap = FxHashMap<String, CheckedFacts>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckedFacts {
    pub clone_blocks: Vec<CloneBlockRecord>,
    pub py_imports: Vec<PythonImportRecord>,
    pub rust_imports: Vec<RustImport>,
    pub script_specs: Vec<ScriptSpecifierRecord>,
    pub py_blocks: Vec<CloneBlockRecord>,
    pub structural_blocks: Vec<CloneBlockRecord>,
    pub rust_backend: Option<RustBackendFacts>,
    pub singleton_facts: Option<SingletonFacts>,
    pub cohesion_facts: Option<CohesionFacts>,
    pub contract_hits: Option<Vec<ContractHit>>,
    pub type_records: Option<Vec<TypeRecordFact>>,
    pub rust_pure_barrel: Option<bool>,
    pub rust_inline_tests: Option<bool>,
    pub rust_dep_facts: Option<RustDepFacts>,
    pub source_signature: Option<FileSignature>,
}

impl CheckedFacts {
    pub(super) fn take(checked: &mut CheckedOutcome) -> Self {
        Self {
            clone_blocks: std::mem::take(&mut checked.clone_blocks),
            py_imports: std::mem::take(&mut checked.py_imports),
            rust_imports: std::mem::take(&mut checked.rust_imports),
            script_specs: std::mem::take(&mut checked.script_specs),
            py_blocks: std::mem::take(&mut checked.py_blocks),
            structural_blocks: std::mem::take(&mut checked.structural_blocks),
            rust_backend: checked.rust_backend.take(),
            singleton_facts: checked.singleton_facts.take(),
            cohesion_facts: checked.cohesion_facts.take(),
            contract_hits: checked.contract_hits.take(),
            type_records: checked.type_records.take(),
            rust_pure_barrel: checked.rust_pure_barrel.take(),
            rust_inline_tests: checked.rust_inline_tests.take(),
            rust_dep_facts: checked.rust_dep_facts.take(),
            source_signature: checked.source_signature.take(),
        }
    }

    pub(super) fn from_checked_ref(checked: &CheckedOutcome) -> Self {
        Self {
            clone_blocks: checked.clone_blocks.clone(),
            py_imports: checked.py_imports.clone(),
            rust_imports: checked.rust_imports.clone(),
            script_specs: checked.script_specs.clone(),
            py_blocks: checked.py_blocks.clone(),
            structural_blocks: checked.structural_blocks.clone(),
            rust_backend: checked.rust_backend.clone(),
            singleton_facts: checked.singleton_facts.clone(),
            cohesion_facts: checked.cohesion_facts.clone(),
            contract_hits: checked.contract_hits.clone(),
            type_records: checked.type_records.clone(),
            rust_pure_barrel: checked.rust_pure_barrel,
            rust_inline_tests: checked.rust_inline_tests,
            rust_dep_facts: checked.rust_dep_facts.clone(),
            source_signature: checked.source_signature,
        }
    }

    pub(super) fn apply(&self, checked: &mut CheckedOutcome) {
        checked.clone_blocks.clone_from(&self.clone_blocks);
        checked.py_imports.clone_from(&self.py_imports);
        checked.rust_imports.clone_from(&self.rust_imports);
        checked.script_specs.clone_from(&self.script_specs);
        checked.py_blocks.clone_from(&self.py_blocks);
        checked.structural_blocks.clone_from(&self.structural_blocks);
        checked.rust_backend.clone_from(&self.rust_backend);
        checked.singleton_facts.clone_from(&self.singleton_facts);
        checked.cohesion_facts.clone_from(&self.cohesion_facts);
        checked.contract_hits.clone_from(&self.contract_hits);
        checked.type_records.clone_from(&self.type_records);
        checked.rust_pure_barrel = self.rust_pure_barrel;
        checked.rust_inline_tests = self.rust_inline_tests;
        checked.rust_dep_facts.clone_from(&self.rust_dep_facts);
        checked.source_signature = self.source_signature;
    }

    pub(super) fn apply_owned(self, checked: &mut CheckedOutcome) {
        checked.clone_blocks = self.clone_blocks;
        checked.py_imports = self.py_imports;
        checked.rust_imports = self.rust_imports;
        checked.script_specs = self.script_specs;
        checked.py_blocks = self.py_blocks;
        checked.structural_blocks = self.structural_blocks;
        checked.rust_backend = self.rust_backend;
        checked.singleton_facts = self.singleton_facts;
        checked.cohesion_facts = self.cohesion_facts;
        checked.contract_hits = self.contract_hits;
        checked.type_records = self.type_records;
        checked.rust_pure_barrel = self.rust_pure_barrel;
        checked.rust_inline_tests = self.rust_inline_tests;
        checked.rust_dep_facts = self.rust_dep_facts;
        checked.source_signature = self.source_signature;
    }
}

pub(super) fn record_facts(recorded: &mut FactsMap, path: &str, facts: Option<CheckedFacts>) {
    match facts {
        Some(facts) => {
            recorded.insert(path.to_string(), facts);
        }
        None => {
            recorded.remove(path);
        }
    }
}
