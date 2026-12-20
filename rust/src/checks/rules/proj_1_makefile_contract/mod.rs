use crate::checks::definitions::{FindingScope, ProjectCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::project::layout::check_layout;

pub const CHECK: ProjectCheck = ProjectCheck {
    anchor: FindingScope::File,
    check_id: "PROJ-1",
    title: "Makefile Contract",
    summary: "Root Makefile targets and component Makefile locations.",
    run: check_layout,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = None;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::tests_support::{TempProject, findings};
    use crate::reports::findings::Severity;

    const CLEAN_MAKEFILE: &str = "dev:\n\t./run\ncheck:\n\tpytest\n\tpristine check .\ncheck-all: check\n";

    #[test]
    fn clean_makefile_reports_no_findings() {
        let project = TempProject::with_makefile(CLEAN_MAKEFILE);
        assert!(findings(&project, CHECK.run).is_empty());
    }

    #[test]
    fn missing_makefile_and_nested_makefiles_report_proj_1() {
        let empty = TempProject::with_files(&[("README.md", "hello\n")]);
        let found = findings(&empty, CHECK.run);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].check_id, "PROJ-1");
        assert_eq!(found[0].severity, Severity::Error);
        assert!(found[0].message.contains("no Makefile at the repository root"));

        let nested = TempProject::with_files(&[("Makefile", CLEAN_MAKEFILE), ("api/Makefile", CLEAN_MAKEFILE)]);
        let found = findings(&nested, CHECK.run);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].check_id, "PROJ-1");
        assert_eq!(found[0].severity, Severity::Warning);
        assert!(found[0].message.contains("api/Makefile"));
    }
}
