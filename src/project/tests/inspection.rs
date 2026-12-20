use std::path::Path;

use super::*;
use crate::reports::findings::FindingKind;

fn expected(severity: Severity, message: &str) -> (Severity, String) {
    (severity, message.to_string())
}
#[test]
fn current_repository_project_check_is_clean() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let Some(root) = manifest_dir
        .ancestors()
        .find(|directory| directory.join("Makefile").exists() && directory.join("pyproject.toml").exists())
    else {
        return;
    };
    let report = inspect_project(root);
    assert!(
        report.findings.is_empty(),
        "project self-check must report zero findings: {:#?}",
        report.findings
    );
}
#[test]
fn stale_contract_globs_are_warnings_in_contract_order() {
    let (_project, report) = inspect(&[
        (
            "pristine.toml",
            "isolated = [\"src/features/*\", \"src/missing_features/*\"]\n\n[[boundaries]]\nfrom = \"src/domain/**\"\nforbid = [\"src/web/**\", \"src/ghost/**\"]\n\n[[ownership]]\nonly_in = [\"src/db/**\", \"src/nowhere/**\"]\nimports = [\"sqlite3\"]\n",
        ),
        ("src/features/auth/login.py", "VALUE = 1\n"),
        ("src/domain/order.py", "VALUE = 1\n"),
        ("src/web/view.py", "VALUE = 1\n"),
        ("src/db/repo.py", "VALUE = 1\n"),
    ]);
    assert_eq!(
        messages(&report, "PROJ-3"),
        vec![
            expected(
                Severity::Warning,
                "stale contract glob 'src/ghost/**' in boundaries.forbid matches no files in the repository"
            ),
            expected(
                Severity::Warning,
                "stale contract glob 'src/missing_features/*' in isolated matches no files in the repository"
            ),
            expected(
                Severity::Warning,
                "stale contract glob 'src/nowhere/**' in ownership.only_in matches no files in the repository"
            ),
        ]
    );
}
#[test]
fn contract_excludes_broad_source_patterns() {
    let (_project, report) = inspect(&[("pristine.toml", "exclude = [\"src/**\"]\n")]);
    assert_eq!(
        messages(&report, "PROJ-3"),
        vec![expected(
            Severity::Error,
            "pristine contract excludes broad source patterns (src/**); restrict exclude to generated or vendored paths"
        )]
    );
}
#[test]
fn contract_validation_errors_are_verification_findings() {
    let (_project, report) = inspect(&[("pristine.toml", "service_dirs = [1]\n")]);
    let finding = find_finding(&report, "service_dirs");
    assert_eq!(finding.check_id, "PROJ-3");
    assert_eq!(finding.kind, FindingKind::Verification);
    assert_eq!(finding.severity, Severity::Error);
    assert_eq!(
        finding.message,
        "pristine contract.service_dirs must be a list of non-empty strings"
    );
}
#[test]
fn contracts_load_from_pyproject_and_prefer_pristine_toml() {
    let (_project, report) = inspect(&[
        (
            "pyproject.toml",
            "[project]\nname = \"app\"\n[tool.pristine]\nisolated = [\"src/ghost/*\"]\n",
        ),
        ("src/feature/x.py", "VALUE = 1\n"),
    ]);
    assert!(has_message(
        &report,
        "PROJ-3",
        "stale contract glob 'src/ghost/*' in isolated"
    ));
    let (_project, report) = inspect(&[
        ("pristine.toml", "isolated = [\"src/feature/*\"]\n"),
        (
            "pyproject.toml",
            "[project]\nname = \"app\"\n[tool.pristine]\nisolated = [\"src/ghost/*\"]\n",
        ),
        ("src/feature/x.py", "VALUE = 1\n"),
    ]);
    assert!(!has_message(&report, "PROJ-3", "stale contract glob"));
}
#[test]
fn invalid_manifest_is_unchecked_and_never_a_finding() {
    let (_project, report) = inspect(&[("package.json", "{")]);
    assert!(messages(&report, "PROJ-3").is_empty());
    let unchecked: Vec<&String> = report
        .unchecked
        .iter()
        .filter(|(path, _)| path.ends_with("package.json"))
        .map(|(_, reason)| reason)
        .collect();
    assert_eq!(unchecked.len(), 1);
    assert!(unchecked[0].starts_with("invalid package.json"));
}
