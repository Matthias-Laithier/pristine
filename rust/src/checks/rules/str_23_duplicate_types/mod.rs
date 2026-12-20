mod filter;

use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::checks::core::clones_and_types::duplicate_types::{
    ExtractedType,
    compare::{CHECK_ID, Ecosystem, TypeRecord, findings_for_records, raw_records, suffix_ecosystem},
    extract_python_types, extract_rust_types, extract_script_types, is_skipped,
    rust::rust_candidates,
};
use crate::checks::core::clones_and_types::io::expand_compared_files;
use crate::checks::definitions::{Fact, FindingScope, PathCheck, PathCheckContext};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::files::classification::is_generated;
use crate::files::path_roles::{PYTEST_CONFTEST, TEST_FILE_NAME, holds_test_material};
use crate::imports::edges::read_source_text;
use crate::reports::findings::Finding;
use crate::reports::outcomes::Outcome;

use filter::{active_ecosystems, is_active, prune_unique_records, resolve_record_roots};

pub const SUMMARY: &str = concat!(
    "Python models (BaseModel, dataclass, TypedDict), TypeScript interfaces or object type aliases, and Rust structs ",
    "with named fields are checked when they have at least 3 fields and duplicate a type in another file within the ",
    "same manifest root and ecosystem: either matching by name with Jaccard field similarity >= 0.75, or sharing the ",
    "exact same 5+ field names under a different name. Tests, declaration files, migrations, generated code, generic ",
    "boilerplate names, distinct inheritance bases, and isolated feature boundaries are exempt."
);

const TEST_MARKERS: &str = "test spec e2e cypress __mocks__ fixtures __snapshots__";
const EXEMPT_FOLDERS: &str = "alembic generated vendored stories fixtures examples scripts template templates";

pub const CHECK: PathCheck = PathCheck {
    languages: &["python", "typescript", "rust"],
    check_id: CHECK_ID,
    anchor: FindingScope::Line,
    facts: &[Fact::Types],
    title: "Duplicate Type and Model Definitions",
    summary: SUMMARY,
    run: run_duplicate_types,
};

#[cfg(test)]
const RUST_USER_STRUCT: &str = concat!(
    "pub struct Account {\n",
    "    pub id: u64,\n",
    "    pub email: String,\n",
    "    pub tier: String,\n",
    "}\n",
);

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::path(
    "src/billing/exact.rs",
    &[
        ("src/lib.rs", "pub mod billing;\n"),
        ("src/billing/mod.rs", "pub mod exact;\npub mod invoice;\n"),
        ("src/billing/exact.rs", RUST_USER_STRUCT),
        ("src/billing/invoice.rs", RUST_USER_STRUCT),
    ],
));

fn run_duplicate_types(context: &PathCheckContext<'_>) -> Vec<Finding> {
    duplicate_type_findings(context.files, context.outcomes)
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

fn collect_records(paths: &[String], outcomes: &FxHashMap<String, Outcome>, active: [bool; 3]) -> Vec<TypeRecord> {
    let compared = if active[0] || active[1] {
        expand_compared_files(paths)
    } else {
        std::sync::Arc::default()
    };
    let rust_paths = if active[2] {
        rust_candidates(paths, outcomes)
    } else {
        Vec::new()
    };
    let kept = kept_directories(&compared, &rust_paths);
    compared
        .par_iter()
        .chain(rust_paths.par_iter())
        .filter(|path| !is_skipped(outcomes, path))
        .filter_map(|path| {
            ecosystem_with(path, |folder| kept.get(folder).copied().unwrap_or(true))
                .filter(|&ecosystem| is_active(ecosystem, active))
                .map(|ecosystem| (path, ecosystem))
        })
        .flat_map_iter(|(path, ecosystem)| file_records(path, ecosystem, outcomes))
        .collect()
}

fn duplicate_type_findings(paths: &[String], outcomes: &FxHashMap<String, Outcome>) -> Vec<Finding> {
    let checked: FxHashSet<String> = paths
        .iter()
        .filter(|path| !is_skipped(outcomes, path))
        .cloned()
        .collect();
    let active = active_ecosystems(&checked);
    if !active.iter().any(|&present| present) {
        return Vec::new();
    }
    let candidates = prune_unique_records(collect_records(paths, outcomes, active));
    if candidates.len() < 2 {
        return Vec::new();
    }
    findings_for_records(resolve_record_roots(candidates), paths, &checked)
}

#[cfg(test)]
mod tests;
