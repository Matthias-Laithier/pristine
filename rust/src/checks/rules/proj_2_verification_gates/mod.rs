use crate::checks::definitions::{FindingScope, ProjectCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::project::gates::check_gates;

pub const CHECK: ProjectCheck = ProjectCheck {
    anchor: FindingScope::Line,
    check_id: "PROJ-2",
    title: "Verification Gates",
    summary: "The complete gate includes the fast gate.",
    run: check_gates,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = None;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::tests_support::{TempProject, findings};
    use crate::reports::findings::Severity;

    #[test]
    fn complete_gate_including_fast_gate_with_pristine_passes() {
        let project = TempProject::with_makefile(
            "dev:\n\t./run\ncheck:\n\tpytest\n\tpristine check .\ncheck-all: check\n\tpytest -m slow\n",
        );
        assert!(findings(&project, CHECK.run).is_empty());
    }

    #[test]
    fn disconnected_complete_gate_and_missing_pristine_report_proj_2() {
        let project = TempProject::with_makefile("dev:\n\t./run\ncheck:\n\tpytest\ncheck-all:\n\tpytest -m slow\n");
        let found = findings(&project, CHECK.run);
        assert_eq!(found.len(), 2);
        assert!(found.iter().all(|finding| finding.check_id == "PROJ-2"));
        assert!(found.iter().all(|finding| finding.severity == Severity::Error));
        assert!(
            found
                .iter()
                .any(|finding| finding.message.contains("'check-all' does not run 'check'"))
        );
        assert!(
            found
                .iter()
                .any(|finding| finding.message.contains("make check does not run pristine"))
        );
    }
}
