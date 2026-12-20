use crate::checks::definitions::{CheckLanguages, Fact, FileCheck, FindingScope, PathCheck, PathCheckContext};
use crate::checks::rules::{DiscoveredRustCoverage, RegisteredCheck, RustCoverage, RustPathCase};
use crate::reports::findings::{Finding, Severity};
use crate::reports::outcomes::Outcome;
use crate::syntax::ParsedFile;

use super::discovered::{collect_discovered_file_cases, collect_discovered_path_cases, run_discovered_path_case};

static RUST_FILE_CHECK: FileCheck = FileCheck {
    anchor: FindingScope::Line,
    check_id: "STR-901",
    title: "Synthetic Rust File Check",
    summary: "Synthetic.",
    languages: CheckLanguages::RustOnly,
    run: noop_file,
};

static PY_FILE_CHECK: FileCheck = FileCheck {
    anchor: FindingScope::Line,
    check_id: "STR-902",
    title: "Synthetic Python File Check",
    summary: "Synthetic.",
    languages: CheckLanguages::PythonOnly,
    run: noop_file,
};

static RUST_PATH_CHECK: PathCheck = PathCheck {
    anchor: FindingScope::File,
    facts: &[],
    languages: &["rust"],
    check_id: "DEP-901",
    title: "Synthetic Rust Path Check",
    summary: "Synthetic.",
    run: flag_bad_rs,
};

fn noop_file(_: &ParsedFile) -> Vec<Finding> {
    Vec::new()
}

#[test]
fn path_fixture_extracts_the_requested_backend_facts() {
    let check = PathCheck {
        facts: &[Fact::RustBackend],
        run: |ctx| {
            ctx.outcomes
                .iter()
                .filter_map(|(path, outcome)| {
                    let Outcome::Checked(result) = outcome else { return None };
                    let facts = result.rust_backend.as_ref()?;
                    let (line, _) = facts.env_keys.get("PORT")?;
                    Some(Finding::code(path, *line, "DEP-901", Severity::Warning, "port"))
                })
                .collect()
        },
        ..RUST_PATH_CHECK
    };
    let directory = crate::services::test_support::TestDirectory::new("pristine-backend-facts");
    let file = directory.path().join("lib.rs");
    std::fs::write(&file, "fn port() { let _ = std::env::var(\"PORT\"); }").unwrap();
    let files = [file.to_string_lossy().into_owned()];
    let findings = crate::engine::run_path_fixture(&files, &check);
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].message, "port");
    let without = PathCheck { facts: &[], ..check };
    assert!(crate::engine::run_path_fixture(&files, &without).is_empty());
}

fn flag_bad_rs(ctx: &PathCheckContext) -> Vec<Finding> {
    ctx.files
        .iter()
        .filter(|path| {
            path.ends_with("/src/bad.rs")
                && matches!(ctx.outcomes.get(*path), Some(Outcome::Checked(result)) if result.rust_backend.is_none())
        })
        .map(|path| Finding::code(path, 1, "DEP-901", Severity::Error, "synthetic path finding"))
        .collect()
}

#[test]
fn enforces_colocated_file_coverage_presence_and_kind() {
    let missing_file = [DiscoveredRustCoverage {
        module: "missing_file",
        check: RegisteredCheck::File(&RUST_FILE_CHECK),
        case: None,
    }];
    assert!(collect_discovered_file_cases(&missing_file).is_err());

    let extra_non_rust = [DiscoveredRustCoverage {
        module: "extra_non_rust",
        check: RegisteredCheck::File(&PY_FILE_CHECK),
        case: Some(RustCoverage::production("src/a.rs", "fn a() {}\n")),
    }];
    assert!(collect_discovered_file_cases(&extra_non_rust).is_err());

    let wrong_variant = [DiscoveredRustCoverage {
        module: "wrong_variant",
        check: RegisteredCheck::File(&RUST_FILE_CHECK),
        case: Some(RustCoverage::path("src/a.rs", &[("src/a.rs", "fn a() {}\n")])),
    }];
    assert!(collect_discovered_file_cases(&wrong_variant).is_err());
}

#[test]
fn enforces_and_runs_colocated_path_coverage() {
    let missing_path = [DiscoveredRustCoverage {
        module: "missing_path",
        check: RegisteredCheck::Path(&RUST_PATH_CHECK),
        case: None,
    }];
    assert!(collect_discovered_path_cases(&missing_path).is_err());

    let valid_path = [DiscoveredRustCoverage {
        module: "valid_path",
        check: RegisteredCheck::Path(&RUST_PATH_CHECK),
        case: Some(RustCoverage::path(
            "src/bad.rs",
            &[
                ("src/lib.rs", "pub mod bad;\n"),
                ("src/bad.rs", "pub fn trigger() {}\n"),
            ],
        )),
    }];
    let collected = collect_discovered_path_cases(&valid_path).unwrap();
    assert_eq!(collected.len(), 1);
    let (check, case): (&PathCheck, RustPathCase) = collected[0];
    run_discovered_path_case(check, case);
}
