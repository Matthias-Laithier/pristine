use std::collections::BTreeSet;

use rustc_hash::FxHashMap;

use crate::reports::outcomes::Outcome;
use crate::syntax::{Language, ParsedFile};

pub(crate) mod compare;
mod python;
pub(crate) mod rust;
mod script;
mod script_fields;

pub use python::extract_python_types;
pub use rust::extract_rust_types;
pub use script::extract_script_types;

pub const MIN_FIELDS: usize = 3;
pub const MIN_RENAMED_FIELDS: usize = 5;

pub const PY_MANIFESTS: &[&str] = &["pyproject.toml", "setup.py", "setup.cfg"];
pub const TS_MANIFESTS: &[&str] = &["package.json", "tsconfig.json"];
pub const RUST_MANIFESTS: &[&str] = &["Cargo.toml"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedType {
    pub name: String,
    pub line: usize,
    pub fields: BTreeSet<String>,
    pub bases: BTreeSet<String>,
}

pub type Facts = (String, usize, Vec<String>, Vec<String>);

pub(crate) fn is_skipped(outcomes: &FxHashMap<String, Outcome>, path: &str) -> bool {
    matches!(
        outcomes.get(path),
        Some(Outcome::Skipped(_) | Outcome::Unchecked(_) | Outcome::Unsupported(_))
    )
}

pub fn extract_type_facts(parsed: &ParsedFile) -> Vec<Facts> {
    let records = match parsed.language {
        Language::Python => python::extract_python_tree(&parsed.text, &parsed.tree),
        Language::Rust => rust::extract_rust_tree(&parsed.text, &parsed.tree),
        language if language.is_script() => script::extract_script_types(&parsed.text),
        _ => Vec::new(),
    };
    records
        .into_iter()
        .map(|record| {
            (
                record.name,
                record.line,
                record.fields.into_iter().collect(),
                record.bases.into_iter().collect(),
            )
        })
        .collect()
}
