use crate::checks::definitions::{FindingScope, ProjectCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::project::installs::unfrozen_installs;
use crate::project::lockfiles::check_lockfiles;
use crate::project::repository::loading::Project;
use crate::project::runtimes::unpinned_runtimes;
use crate::reports::findings::Finding;

pub const CHECK: ProjectCheck = ProjectCheck {
    anchor: FindingScope::FileOnFirstLine,
    check_id: "PROJ-4",
    title: "Reproducible Dependencies",
    summary: "Supported lockfiles, frozen installs and runtime declarations.",
    run,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = None;

fn run(project: &Project) -> Vec<Finding> {
    let mut findings = check_lockfiles(project);
    findings.extend(unfrozen_installs(project));
    findings.extend(unpinned_runtimes(project));
    findings
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::tests_support::{TempProject, findings};
    use crate::reports::findings::Severity;

    #[test]
    fn pinned_runtime_and_frozen_install_pass() {
        let project = TempProject::with_files(&[
            (
                "pyproject.toml",
                "[project]\nname = \"app\"\nrequires-python = \">=3.13\"\n",
            ),
            ("Makefile", "install:\n\tuv sync --locked\n"),
        ]);
        assert!(findings(&project, CHECK.run).is_empty());
    }

    #[test]
    fn lockfile_conflicts_unfrozen_installs_and_unpinned_runtimes_report_proj_4() {
        let project = TempProject::with_files(&[
            ("package.json", "{}"),
            ("package-lock.json", "{}"),
            ("pnpm-lock.yaml", ""),
            ("Makefile", "install:\n\tpnpm install\n"),
        ]);
        let found = findings(&project, CHECK.run);
        assert_eq!(found.len(), 3);
        assert!(found.iter().all(|finding| finding.check_id == "PROJ-4"));
        assert!(found.iter().any(|finding| finding.severity == Severity::Error
            && finding.message.contains("conflicting JavaScript lockfiles")));
        assert!(found.iter().any(|finding| finding.severity == Severity::Error
            && finding.message.contains("'pnpm install' can rewrite the lockfile")));
        assert!(found.iter().any(|finding| finding.severity == Severity::Warning
            && finding.message.contains("the Node.js version is not pinned")));
    }
}
