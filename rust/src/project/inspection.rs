use std::path::Path;

use rustc_hash::FxHashMap;

use crate::checks::registry::project_checks;
use crate::project::repository::loading::load_project;
use crate::reports::findings::Finding;
#[cfg(test)]
use crate::reports::findings::Severity;
use crate::reports::outcomes::{CheckedOutcome, Outcome};
use crate::reports::report::{Report, build_report};

pub fn inspect_project(directory: &Path) -> Report {
    let project = load_project(directory);
    let mut findings: Vec<Finding> = Vec::new();
    for check in project_checks() {
        findings.extend((check.run)(&project));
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
