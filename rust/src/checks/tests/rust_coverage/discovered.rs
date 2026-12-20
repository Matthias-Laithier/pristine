use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use crate::checks::definitions::{FileCheck, PathCheck};
use crate::checks::rules::{DiscoveredRustCoverage, RegisteredCheck, RustCoverage, RustFileCase, RustPathCase};
use crate::engine::run_path_fixture;
use crate::reports::findings::FindingKind;
use crate::services::test_support::TestDirectory;
use crate::syntax::{Language, ParsedFile};

use crate::files::test_support::{commit_all, git, init_repo};

const DEFAULT_CARGO_TOML: &str = "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n";

fn write_fixture(root: &Path, relative: &str, content: &str) -> String {
    let target = root.join(relative);
    assert!(
        Path::new(relative)
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
    );
    if relative.ends_with(".rs") {
        let parsed = ParsedFile::parse(relative.into(), Language::Rust, content.into(), false).unwrap();
        assert!(!parsed.root().has_error(), "invalid Rust path fixture: {relative}");
    }
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    fs::write(&target, content).unwrap();
    target.to_string_lossy().into_owned()
}

fn validate_file_entry(
    module: &str,
    check: &'static FileCheck,
    case: Option<RustCoverage>,
) -> Result<Option<(&'static FileCheck, RustFileCase)>, String> {
    match (check.languages.supports(Language::Rust), case) {
        (true, Some(RustCoverage::File(file_case))) => Ok(Some((check, file_case))),
        (true, None) => Err(format!(
            "discovered Rust file check {} (rules::{module}) must define RUST_COVERAGE = Some(RustCoverage::...)",
            check.check_id
        )),
        (true, Some(RustCoverage::Path(_))) => Err(format!(
            "discovered Rust file check {} (rules::{module}) must use a file RustCoverage variant, not Path",
            check.check_id
        )),
        (false, Some(_)) => Err(format!(
            "non-Rust file check {} (rules::{module}) must set RUST_COVERAGE = None",
            check.check_id
        )),
        (false, None) => Ok(None),
    }
}

fn validate_path_entry(
    module: &str,
    check: &'static PathCheck,
    case: Option<RustCoverage>,
) -> Result<Option<(&'static PathCheck, RustPathCase)>, String> {
    match (check.languages.contains(&"rust"), case) {
        (true, Some(RustCoverage::Path(path_case))) => Ok(Some((check, path_case))),
        (true, None) => Err(format!(
            "discovered Rust path check {} (rules::{module}) must define RUST_COVERAGE = Some(RustCoverage::path(...))",
            check.check_id
        )),
        (true, Some(RustCoverage::File(_))) => Err(format!(
            "discovered Rust path check {} (rules::{module}) must use RustCoverage::path(...), not a file variant",
            check.check_id
        )),
        (false, Some(_)) => Err(format!(
            "non-Rust path check {} (rules::{module}) must set RUST_COVERAGE = None",
            check.check_id
        )),
        (false, None) => Ok(None),
    }
}

pub(super) fn collect_discovered_file_cases(
    entries: &[DiscoveredRustCoverage],
) -> Result<Vec<(&'static FileCheck, RustFileCase)>, String> {
    let mut cases = Vec::new();
    for entry in entries {
        if matches!(entry.check, RegisteredCheck::Project(_)) && entry.case.is_some() {
            return Err(format!("project rule {} must set RUST_COVERAGE = None", entry.module));
        }
        let check = match entry.check {
            RegisteredCheck::File(check) => check,
            RegisteredCheck::Visitor(check) => &check.check,
            _ => continue,
        };
        if let Some(case) = validate_file_entry(entry.module, check, entry.case)? {
            cases.push(case);
        }
    }
    Ok(cases)
}

pub(super) fn collect_discovered_path_cases(
    entries: &[DiscoveredRustCoverage],
) -> Result<Vec<(&'static PathCheck, RustPathCase)>, String> {
    let mut cases = Vec::new();
    for entry in entries {
        if let RegisteredCheck::Path(check) = entry.check
            && let Some(case) = validate_path_entry(entry.module, check, entry.case)?
        {
            cases.push(case);
        }
    }
    Ok(cases)
}

fn normalized_relative(root: &Path, path: &str) -> String {
    let candidate = Path::new(path);
    candidate
        .strip_prefix(root)
        .unwrap_or(candidate)
        .to_string_lossy()
        .replace('\\', "/")
}

pub(super) fn run_discovered_path_case(check: &PathCheck, case: RustPathCase) {
    let crate_dir = TestDirectory::new("pristine-rule");
    let root = crate_dir.path().canonicalize().unwrap();
    let files = fixture_files(&root, case);
    let matched_paths: BTreeSet<String> = run_path_fixture(&files, check)
        .into_iter()
        .filter(|finding| finding.check_id == check.check_id && finding.kind == FindingKind::Code)
        .map(|finding| normalized_relative(&root, &finding.path))
        .collect();
    assert!(
        matched_paths.contains(case.expected_path),
        "expected {} on {} to fire; observed paths: {:?}",
        check.check_id,
        case.expected_path,
        matched_paths
    );
}

fn fixture_files(root: &Path, case: RustPathCase) -> Vec<String> {
    let mut files = Vec::new();
    if !case.files.iter().any(|(path, _)| *path == "Cargo.toml") {
        files.push(write_fixture(
            root,
            "Cargo.toml",
            case.manifest.unwrap_or(DEFAULT_CARGO_TOML),
        ));
    } else {
        assert!(case.manifest.is_none(), "pass the manifest only once");
    }
    files.extend(case.files.iter().map(|&(rel, text)| write_fixture(root, rel, text)));
    if let Some((original, edited)) = case.migration {
        init_repo(root);
        write_fixture(root, case.expected_path, original);
        commit_all(root, "initial migration");
        assert!(git(root, &["update-ref", "refs/remotes/origin/main", "HEAD"]));
        files.push(write_fixture(root, case.expected_path, edited));
    }
    files
}
