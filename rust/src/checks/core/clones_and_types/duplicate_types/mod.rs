use std::collections::BTreeSet;

use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::checks::definitions::PathCheck;
use crate::files::classification::is_generated;
use crate::files::path_roles::{PYTEST_CONFTEST, TEST_FILE_NAME, holds_test_material};
use crate::imports::edges::read_source_text;
use crate::imports::repository::roots::{RootCaches, nearest_manifest_root_with};
use crate::reports::findings::Finding;
use crate::reports::outcomes::Outcome;
use crate::syntax::{Language, ParsedFile};

mod compare;
mod python;
mod rust;
mod script;
mod script_fields;

pub use python::extract_python_types;
pub use rust::extract_rust_types;
pub use script::extract_script_types;

use compare::{CHECK_ID, Ecosystem, TypeRecord, raw_records, suffix_ecosystem};

pub const MIN_FIELDS: usize = 3;
pub const MIN_RENAMED_FIELDS: usize = 5;

pub const SUMMARY: &str = concat!(
    "Python models (BaseModel, dataclass, TypedDict), TypeScript interfaces or object type aliases, and Rust structs ",
    "with named fields are checked when they have at least 3 fields and duplicate a type in another file within the ",
    "same manifest root and ecosystem: either matching by name with Jaccard field similarity >= 0.75, or sharing the ",
    "exact same 5+ field names under a different name. Tests, declaration files, migrations, generated code, generic ",
    "boilerplate names, distinct inheritance bases, and isolated feature boundaries are exempt."
);
pub const PY_MANIFESTS: &[&str] = &["pyproject.toml", "setup.py", "setup.cfg"];
pub const TS_MANIFESTS: &[&str] = &["package.json", "tsconfig.json"];
pub const RUST_MANIFESTS: &[&str] = &["Cargo.toml"];

const TEST_MARKERS: &str = "test spec e2e cypress __mocks__ fixtures __snapshots__";
const EXEMPT_FOLDERS: &str = "alembic generated vendored stories fixtures examples scripts template templates";

pub const CHECK: PathCheck = PathCheck {
    check_id: CHECK_ID,
    title: "Duplicate Type and Model Definitions",
    summary: SUMMARY,
    run: |context| duplicate_type_findings(context.files, context.outcomes),
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedType {
    pub name: String,
    pub line: usize,
    pub fields: BTreeSet<String>,
    pub bases: BTreeSet<String>,
}

pub type Facts = (String, usize, Vec<String>, Vec<String>);

pub(super) fn is_skipped(outcomes: &FxHashMap<String, Outcome>, path: &str) -> bool {
    matches!(
        outcomes.get(path),
        Some(Outcome::Skipped(_) | Outcome::Unchecked(_) | Outcome::Unsupported(_))
    )
}

fn exempt_directory_part(part: &str) -> bool {
    let lowered = part.to_lowercase();
    let test_marker = TEST_MARKERS.split(' ').any(|marker| lowered.contains(marker));
    (test_marker && holds_test_material(part))
        || EXEMPT_FOLDERS.split(' ').any(|folder| folder == lowered.as_str())
        || lowered.contains("migration")
        || lowered.ends_with("generated")
}

fn ecosystem_with(path: &str, kept: impl Fn(&str) -> bool) -> Option<Ecosystem> {
    let ecosystem = suffix_ecosystem(path)?;
    let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
    let lowered = name.to_ascii_lowercase();
    let test_name = ["test", "spec", "cy"].iter().any(|marker| lowered.contains(marker));
    let rust_test = lowered == "test.rs" || lowered == "tests.rs" || lowered.ends_with("_test.rs");
    if lowered == PYTEST_CONFTEST
        || (test_name && TEST_FILE_NAME.is_match(&lowered))
        || (ecosystem == Ecosystem::Rust && rust_test)
        || !kept(folder)
    {
        return None;
    }
    Some(ecosystem)
}

fn file_records(path: &str, ecosystem: Ecosystem, outcomes: &FxHashMap<String, Outcome>) -> Vec<TypeRecord> {
    if let Some(Outcome::Checked(checked)) = outcomes.get(path)
        && let Some(facts) = checked.type_records.as_deref()
    {
        let raw = facts
            .iter()
            .map(|(name, line, fields, bases)| ExtractedType {
                name: name.clone(),
                line: *line,
                fields: fields.iter().cloned().collect(),
                bases: bases.iter().cloned().collect(),
            })
            .collect();
        return raw_records(path, ecosystem, raw);
    }
    let Some(text) = read_source_text(path) else {
        return Vec::new();
    };
    if !matches!(outcomes.get(path), Some(Outcome::Checked(_))) && is_generated(&text) {
        return Vec::new();
    }
    let raw = match ecosystem {
        Ecosystem::Python => extract_python_types(&text),
        Ecosystem::TypeScript => extract_script_types(&text),
        Ecosystem::Rust => extract_rust_types(&text),
    };
    raw_records(path, ecosystem, raw)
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

fn kept_directories<'a>(compared: &'a [String], rust_paths: &'a [String]) -> FxHashMap<&'a str, bool> {
    let folders: FxHashSet<&str> = compared
        .iter()
        .chain(rust_paths.iter())
        .map(|path| path.rsplit_once('/').map_or("", |(folder, _)| folder))
        .collect();
    folders
        .into_iter()
        .map(|folder| {
            let lowered = folder.to_lowercase();
            (folder, lowered.split('/').all(|part| !exempt_directory_part(part)))
        })
        .collect()
}

fn resolve_record_roots(records: Vec<TypeRecord>) -> Vec<TypeRecord> {
    records
        .into_par_iter()
        .map_init(RootCaches::default, |caches, mut record| {
            let manifests = match record.ecosystem {
                Ecosystem::Python => PY_MANIFESTS,
                Ecosystem::TypeScript => TS_MANIFESTS,
                Ecosystem::Rust => RUST_MANIFESTS,
            };
            record.root = nearest_manifest_root_with(&record.path, manifests, Some(&mut *caches));
            record
        })
        .collect()
}

fn duplicate_type_findings(paths: &[String], outcomes: &FxHashMap<String, Outcome>) -> Vec<Finding> {
    let checked: FxHashSet<String> = paths
        .iter()
        .filter(|path| !is_skipped(outcomes, path))
        .cloned()
        .collect();
    if !checked.iter().any(|path| suffix_ecosystem(path).is_some()) {
        return Vec::new();
    }
    let compared = super::io::expand_compared_files(paths, outcomes);
    let rust_paths = rust::rust_candidates(paths, outcomes);
    let kept = kept_directories(&compared, &rust_paths);
    let records: Vec<TypeRecord> = compared
        .par_iter()
        .chain(rust_paths.par_iter())
        .filter(|path| !is_skipped(outcomes, path))
        .filter_map(|path| {
            ecosystem_with(path, |folder| kept.get(folder).copied().unwrap_or(true)).map(|ecosystem| (path, ecosystem))
        })
        .flat_map_iter(|(path, ecosystem)| file_records(path, ecosystem, outcomes))
        .collect();
    compare::findings_for_records(resolve_record_roots(records), paths, &checked)
}
