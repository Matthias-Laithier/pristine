use std::path::Path;

use rustc_hash::FxHashMap;

use crate::project::contract::{ContractError, RepoContract, load_contract};
use crate::project::repository::loading::{Project, load_project};
use crate::project::repository::paths::full_match;
use crate::project::{automation, gates, installs, layout, lockfiles, runtimes, strict_mode};
use crate::reports::findings::{Finding, Severity};
use crate::reports::outcomes::{CheckedOutcome, Outcome};
use crate::reports::report::{Report, build_report};

pub const CHECK_GROUPS: &[(&str, &str, &str)] = &[
    (
        "PROJ-1",
        "Makefile Contract",
        "Root Makefile targets and component Makefile locations.",
    ),
    (
        "PROJ-2",
        "Verification Gates",
        "The complete gate includes the fast gate.",
    ),
    (
        "PROJ-3",
        "Static Analysis",
        "Supported formatter, lint, type-checker configuration and gate commands.",
    ),
    (
        "PROJ-4",
        "Reproducible Dependencies",
        "Supported lockfiles, frozen installs and runtime declarations.",
    ),
];
type ProjectCheck = fn(&Project) -> Vec<Finding>;
fn project_checks() -> Vec<ProjectCheck> {
    let mut checks: Vec<ProjectCheck> = Vec::new();
    checks.extend_from_slice(layout::CHECKS);
    checks.extend_from_slice(gates::CHECKS);
    checks.extend_from_slice(automation::CHECKS);
    checks.extend_from_slice(strict_mode::CHECKS);
    checks.extend_from_slice(lockfiles::CHECKS);
    checks.extend_from_slice(installs::CHECKS);
    checks.extend_from_slice(runtimes::CHECKS);
    checks
}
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
                "PROJ-3",
                Severity::Warning,
                format!("stale contract glob '{pattern}' in {section} matches no files in the repository"),
            )
        })
        .collect()
}
pub fn inspect_project(directory: &Path) -> Report {
    let project = load_project(directory);
    let mut findings: Vec<Finding> = Vec::new();
    for check in project_checks() {
        findings.extend(check(&project));
    }
    match load_contract(directory) {
        Err(ContractError { path, message }) => {
            findings.push(Finding::verification(path, 1, "PROJ-3", Severity::Error, message))
        }
        Ok(contract) => findings.extend(stale_contract_globs(&project, &contract)),
    }
    let mut outcomes: FxHashMap<String, Outcome> = FxHashMap::default();
    for path in project.reader.checked.borrow().iter() {
        outcomes.insert(project.shown(path), Outcome::checked(CheckedOutcome::new(Vec::new())));
    }
    for (path, reason) in project.reader.unchecked.borrow().iter() {
        outcomes.insert(project.shown(path), Outcome::Unchecked(reason.clone()));
    }
    build_report(&outcomes, findings, Vec::new())
}
#[cfg(test)]
use crate::project::tests_support::TempProject;

#[cfg(test)]
fn inspect(files: &[(&str, &str)]) -> (TempProject, Report) {
    let project = TempProject::with_files(files);
    let report = inspect_project(&project.path());
    (project, report)
}
#[cfg(test)]
fn report(files: &[(&str, &str)]) -> Report {
    inspect(files).1
}
#[cfg(test)]
fn find_finding<'a>(report: &'a Report, text: &str) -> &'a Finding {
    report
        .findings
        .iter()
        .find(|finding| finding.message.contains(text))
        .expect("matching finding")
}
#[cfg(test)]
fn has_message(report: &Report, check_id: &str, text: &str) -> bool {
    messages(report, check_id)
        .iter()
        .any(|(_, message)| message.contains(text))
}
#[cfg(test)]
fn messages(report: &Report, check_id: &str) -> Vec<(Severity, String)> {
    report
        .findings
        .iter()
        .filter(|finding| finding.check_id == check_id)
        .map(|finding| (finding.severity, finding.message.clone()))
        .collect()
}
#[cfg(test)]
mod tests {
    include!("tests/inspection.rs");
}
#[cfg(test)]
mod strictness_tests {
    include!("tests/inspection_strictness.rs");
}
