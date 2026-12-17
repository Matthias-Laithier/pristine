//! PROJ-1: root Makefile targets and component Makefile locations.

use crate::project::repository::loading::{MAKEFILE_NAMES, Project};
use crate::project::repository::makefile::{COMPLETE_GATE, FAST_GATE};
use crate::project::repository::tools::Ecosystem;
use crate::reports::findings::{Finding, Severity};

pub const CHECK_ID: &str = "PROJ-1";
const CONTRACT_TARGETS: &[&str] = &["dev", FAST_GATE, COMPLETE_GATE];

fn missing_makefile(project: &Project) -> Vec<Finding> {
    if project.makefile_path.is_some() {
        return Vec::new();
    }
    vec![Finding::code(
        project.shown("."),
        1,
        CHECK_ID,
        Severity::Error,
        "no Makefile at the repository root; add one with the dev, check, and check-all targets",
    )]
}

fn missing_contract_targets(project: &Project) -> Vec<Finding> {
    let Some(makefile) = &project.makefile else {
        return Vec::new();
    };
    let path = project.shown(&makefile.path);
    CONTRACT_TARGETS
        .iter()
        .filter(|target| !makefile.has_rule(target))
        .map(|target| {
            Finding::code(
                path.clone(),
                1,
                CHECK_ID,
                Severity::Error,
                format!("the Makefile has no '{target}' target"),
            )
        })
        .collect()
}

fn artifact_evidence(project: &Project) -> Option<String> {
    let container_files = project.container_build_files();
    if let Some(first) = container_files.first() {
        return Some(format!("container build file {first}"));
    }
    let manifest = project.root_manifest(Ecosystem::JavaScript)?;
    if manifest.scripts.contains_key("build") {
        Some(format!("'build' script in {}", manifest.path))
    } else {
        None
    }
}

fn missing_build_target(project: &Project) -> Vec<Finding> {
    let Some(makefile) = &project.makefile else {
        return Vec::new();
    };
    if makefile.has_rule("build") {
        return Vec::new();
    }
    let Some(evidence) = artifact_evidence(project) else {
        return Vec::new();
    };
    vec![Finding::code(
        project.shown(&makefile.path),
        1,
        CHECK_ID,
        Severity::Warning,
        format!("the project produces artifacts ({evidence}) but the Makefile has no 'build' target"),
    )]
}

fn component_makefiles(project: &Project) -> Vec<Finding> {
    let nested: Vec<String> = project
        .files_named(MAKEFILE_NAMES)
        .into_iter()
        .filter(|path| path.contains('/'))
        .collect();
    if nested.is_empty() {
        return Vec::new();
    }
    let message = format!(
        "component Makefiles found ({}); keep one Makefile at the repository root",
        nested.join(", ")
    );
    let path = project.makefile_path.clone().unwrap_or_else(|| ".".to_string());
    vec![Finding::code(
        project.shown(&path),
        1,
        CHECK_ID,
        Severity::Warning,
        message,
    )]
}

pub const CHECKS: &[fn(&Project) -> Vec<Finding>] = &[
    missing_makefile,
    missing_contract_targets,
    missing_build_target,
    component_makefiles,
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::repository::loading::load_project;
    use crate::project::tests_support::TempProject;

    const CONTRACT: &str = "dev:\n\t./run\ncheck:\n\tpytest\n\tpristine check .\ncheck-all: check\n";

    fn findings(project: &TempProject) -> Vec<(Severity, String)> {
        let loaded = load_project(&project.path());
        CHECKS
            .iter()
            .flat_map(|check| check(&loaded))
            .map(|finding| (finding.severity, finding.message))
            .collect()
    }

    #[test]
    fn missing_makefile_is_an_error() {
        let project = TempProject::new();
        project.write("README.md", "readme\n");
        assert_eq!(
            findings(&project),
            vec![(
                Severity::Error,
                "no Makefile at the repository root; add one with the dev, check, and check-all targets".to_string()
            )]
        );
    }

    #[test]
    fn contract_targets_and_component_makefiles() {
        let project = TempProject::new();
        project.write("Makefile", CONTRACT);
        project.write("web/Makefile", CONTRACT);
        project.write("node_modules/tool/Makefile", CONTRACT);
        project.write("copier/template/Makefile", CONTRACT);
        assert_eq!(
            findings(&project),
            vec![(
                Severity::Warning,
                "component Makefiles found (web/Makefile); keep one Makefile at the repository root".to_string()
            )]
        );
    }

    #[test]
    fn artifacts_require_a_build_target() {
        let project = TempProject::new();
        project.write("Makefile", CONTRACT);
        project.write("deploy/Dockerfile.api", "FROM python\n");
        assert_eq!(findings(&project), vec![(
            Severity::Warning,
            "the project produces artifacts (container build file deploy/Dockerfile.api) but the Makefile has no 'build' target"
                .to_string()
        )]);
    }

    #[test]
    fn missing_targets_are_errors() {
        let project = TempProject::new();
        project.write("Makefile", "dev:\n\t./run\n");
        let messages: Vec<String> = findings(&project).into_iter().map(|(_, message)| message).collect();
        assert_eq!(
            messages,
            vec![
                "the Makefile has no 'check' target",
                "the Makefile has no 'check-all' target"
            ]
        );
    }
}
