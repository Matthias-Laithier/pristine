use crate::checks::definitions::{FindingScope, ProjectCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::project::automation::automated_quality_checks;
use crate::project::contract::{ContractError, RepoContract, load_contract};
use crate::project::repository::loading::Project;
use crate::project::repository::paths::full_match;
use crate::project::strict_mode::check_strict_mode;
use crate::reports::findings::{Finding, Severity};

pub const CHECK: ProjectCheck = ProjectCheck {
    anchor: FindingScope::FileOnFirstLine,
    check_id: "PROJ-3",
    title: "Static Analysis",
    summary: "Supported formatter, lint, type-checker configuration and gate commands.",
    run,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = None;

fn contract_globs(contract: &RepoContract) -> Vec<(&'static str, String)> {
    let mut globs: Vec<(&'static str, String)> = Vec::new();
    for boundary in &contract.boundaries {
        globs.push(("boundaries.from", boundary.source.clone()));
        globs.extend(
            boundary
                .forbid
                .iter()
                .map(|pattern| ("boundaries.forbid", pattern.clone())),
        );
    }
    globs.extend(contract.isolated.iter().map(|pattern| ("isolated", pattern.clone())));
    for rule in &contract.ownership {
        globs.extend(
            rule.only_in
                .iter()
                .map(|pattern| ("ownership.only_in", pattern.clone())),
        );
    }
    let mut unique: Vec<(&'static str, String)> = Vec::new();
    for entry in globs {
        if !unique.contains(&entry) {
            unique.push(entry);
        }
    }
    unique
}

fn matches_glob(path: &str, pattern: &str) -> bool {
    let cleaned = pattern.trim_end_matches('/');
    !cleaned.is_empty() && (full_match(path, cleaned) || full_match(path, &format!("{cleaned}/**")))
}

fn stale_contract_globs(project: &Project, contract: &RepoContract) -> Vec<Finding> {
    let Some(source_path) = &contract.source_path else {
        return Vec::new();
    };
    let root_matches = contract
        .root_dir
        .as_deref()
        .is_some_and(|root_dir| root_dir == project.root.to_string_lossy().replace('\\', "/"));
    if project.files.is_empty() || !root_matches {
        return Vec::new();
    }
    contract_globs(contract)
        .into_iter()
        .filter(|(_, pattern)| !project.files.iter().any(|path| matches_glob(path, pattern)))
        .map(|(section, pattern)| {
            Finding::code(
                source_path.clone(),
                1,
                CHECK.check_id,
                Severity::Warning,
                format!("stale contract glob '{pattern}' in {section} matches no files in the repository"),
            )
        })
        .collect()
}

fn contract_findings(project: &Project) -> Vec<Finding> {
    match load_contract(&project.root) {
        Err(ContractError { path, message }) => {
            vec![Finding::verification(path, 1, CHECK.check_id, Severity::Error, message)]
        }
        Ok(contract) => stale_contract_globs(project, &contract),
    }
}

fn run(project: &Project) -> Vec<Finding> {
    let mut findings = automated_quality_checks(project);
    findings.extend(check_strict_mode(project));
    findings.extend(contract_findings(project));
    findings
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::repository::loading::load_project;
    use crate::project::tests_support::{TempProject, findings};
    use crate::reports::findings::FindingKind;

    #[test]
    fn clean_rust_gate_and_matching_contract_pass() {
        let project = TempProject::with_files(&[
            ("Cargo.toml", "[package]\nname = \"app\"\n"),
            ("src/lib.rs", "pub fn ok() {}\n"),
            ("pristine.toml", "isolated = [\"src/*\"]\n"),
            (
                "Makefile",
                "check:\n\tcargo fmt --check\n\tcargo clippy -- -D warnings\n",
            ),
        ]);
        assert!(findings(&project, CHECK.run).is_empty());
    }

    #[test]
    fn stale_globs_and_invalid_contracts_are_reported_under_proj_3() {
        let stale = TempProject::with_files(&[
            ("pristine.toml", "isolated = [\"src/missing/*\"]\n"),
            ("src/present.py", "VALUE = 1\n"),
        ]);
        let found = findings(&stale, CHECK.run);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].check_id, "PROJ-3");
        assert_eq!(found[0].severity, Severity::Warning);
        assert!(found[0].message.contains("stale contract glob 'src/missing/*'"));

        let invalid = TempProject::with_files(&[("pristine.toml", "service_dirs = [1]\n")]);
        let found = findings(&invalid, CHECK.run);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].check_id, "PROJ-3");
        assert_eq!(found[0].kind, FindingKind::Verification);
        assert_eq!(found[0].severity, Severity::Error);
    }

    #[test]
    fn parent_contract_globs_are_not_flagged_from_subdirectory() {
        let project = TempProject::with_files(&[
            ("pristine.toml", "isolated = [\"other/*\"]\n"),
            ("sub/app.py", "VALUE = 1\n"),
        ]);
        let loaded = load_project(&project.path().join("sub"));
        assert!((CHECK.run)(&loaded).is_empty());
    }
}
