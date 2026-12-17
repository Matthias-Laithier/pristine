//! PROJ-2: verification gates.

use rustc_hash::FxHashSet;

use crate::project::automation::{self, Invocation};
use crate::project::commands::runners::{hanging_reason, test_runner_calls};
use crate::project::commands::shell::{command_swallows_failure, guarded_program_calls, program_calls};
use crate::project::repository::loading::Project;
use crate::project::repository::makefile::{COMPLETE_GATE, FAST_GATE, reach};
use crate::project::repository::tools::Ecosystem;
use crate::reports::findings::{Finding, Severity};

pub const CHECK_ID: &str = "PROJ-2";
const PRISTINE_PROGRAMS: &[&str] = &["pristine"];
const PRISTINE_CHECK_ARGUMENTS: &[&str] = &["check", "project"];
const MISSING_PRISTINE_MESSAGE: &str =
    "make check does not run pristine; invoke 'pristine check' or 'pristine project' in make check";
const SWALLOWED_GATE_MESSAGE: &str = "make check swallows a non-zero exit code (leading '-' or '|| true' / '|| :' / '|| exit 0'); let every gate check fail the build";

struct DeclaredChecks {
    path: String,
    line: usize,
    source: String,
    invocations: FxHashSet<Invocation>,
}

fn complete_gate_runs_fast_gate(project: &Project) -> Vec<Finding> {
    let Some(makefile) = &project.makefile else {
        return Vec::new();
    };
    if !makefile.has_rule(COMPLETE_GATE) || !makefile.has_rule(FAST_GATE) {
        return Vec::new();
    }
    if reach(makefile, COMPLETE_GATE).targets.contains(FAST_GATE) {
        return Vec::new();
    }
    let Some(rule) = makefile.rule(COMPLETE_GATE) else {
        return Vec::new();
    };
    let message = format!(
        "'{COMPLETE_GATE}' does not run '{FAST_GATE}'; list it as a prerequisite ('{COMPLETE_GATE}: {FAST_GATE} ...') or call '$(MAKE) {FAST_GATE}' in its recipe"
    );
    vec![Finding::code(
        project.shown(&rule.path),
        rule.line,
        CHECK_ID,
        Severity::Error,
        message,
    )]
}

fn declared_checks(project: &Project) -> Vec<DeclaredChecks> {
    let Some(makefile) = &project.makefile else {
        return Vec::new();
    };
    let mut targets: Vec<DeclaredChecks> = makefile
        .named_rules()
        .map(|(name, rule)| DeclaredChecks {
            path: project.shown(&rule.path),
            line: rule.line,
            source: format!("Makefile target '{name}'"),
            invocations: automation::invocations(rule.recipe.iter().map(|line| makefile.expand(line))),
        })
        .collect();
    if let Some(manifest) = project.root_manifest(Ecosystem::JavaScript) {
        let path = project.shown(&manifest.path);
        targets.extend(manifest.scripts.iter().map(|(name, body)| DeclaredChecks {
            path: path.clone(),
            line: 1,
            source: format!("package script '{name}'"),
            invocations: automation::invocations(std::iter::once(body.clone())),
        }));
    }
    targets
        .into_iter()
        .filter(|declared| !declared.invocations.is_empty())
        .collect()
}

fn omitted_checks(project: &Project) -> Vec<Finding> {
    let Some(gate) = automation::fast_gate(project) else {
        return Vec::new();
    };
    let mut findings = Vec::new();
    for declared in declared_checks(project) {
        let mut missing: Vec<Invocation> = declared
            .invocations
            .iter()
            .filter(|invocation| !gate.invocations.contains(*invocation))
            .cloned()
            .collect();
        missing.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.as_str().cmp(right.1.as_str())));
        for (name, role) in missing {
            findings.push(Finding::code(
                declared.path.clone(),
                declared.line,
                CHECK_ID,
                Severity::Error,
                format!(
                    "make check does not run the configured {name} {} declared in {}",
                    role.as_str(),
                    declared.source
                ),
            ));
        }
    }
    findings
}

fn interactive_test_runners(project: &Project) -> Vec<Finding> {
    let Some(gate) = automation::fast_gate(project) else {
        return Vec::new();
    };
    let manifest = project.root_manifest(Ecosystem::JavaScript);
    let scripts = manifest.map(|manifest| manifest.scripts.clone()).unwrap_or_default();
    let calls = test_runner_calls(&gate.direct_commands, &scripts);
    let mut reasons: Vec<&'static str> = Vec::new();
    for call in &calls {
        if let Some(reason) = hanging_reason(call) {
            if !reasons.contains(&reason) {
                reasons.push(reason);
            }
        }
    }
    let path = project.shown(&gate.rule.path);
    reasons
        .into_iter()
        .map(|reason| Finding::code(path.clone(), gate.rule.line, CHECK_ID, Severity::Error, reason))
        .collect()
}

fn pristine_in_fast_gate(project: &Project) -> Vec<Finding> {
    let Some(gate) = automation::fast_gate(project) else {
        return Vec::new();
    };
    let mut calls: Vec<Vec<String>> = Vec::new();
    for command in &gate.commands {
        calls.extend(
            program_calls(command, PRISTINE_PROGRAMS)
                .into_iter()
                .map(|(_, arguments)| arguments),
        );
        calls.extend(
            guarded_program_calls(command, PRISTINE_PROGRAMS)
                .into_iter()
                .map(|(_, arguments)| arguments),
        );
    }
    let runs_check = calls.iter().any(|arguments| {
        arguments
            .iter()
            .find(|argument| !argument.starts_with('-'))
            .is_some_and(|argument| PRISTINE_CHECK_ARGUMENTS.contains(&argument.as_str()))
    });
    if runs_check {
        return Vec::new();
    }
    vec![Finding::code(
        project.shown(&gate.rule.path),
        gate.rule.line,
        CHECK_ID,
        Severity::Error,
        MISSING_PRISTINE_MESSAGE,
    )]
}

fn swallowed_gate_failures(project: &Project) -> Vec<Finding> {
    let Some(gate) = automation::fast_gate(project) else {
        return Vec::new();
    };
    if !gate.commands.iter().any(|command| command_swallows_failure(command)) {
        return Vec::new();
    }
    vec![Finding::code(
        project.shown(&gate.rule.path),
        gate.rule.line,
        CHECK_ID,
        Severity::Error,
        SWALLOWED_GATE_MESSAGE,
    )]
}

pub const CHECKS: &[fn(&Project) -> Vec<Finding>] = &[
    complete_gate_runs_fast_gate,
    omitted_checks,
    interactive_test_runners,
    swallowed_gate_failures,
    pristine_in_fast_gate,
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::repository::loading::load_project;
    use crate::project::tests_support::TempProject;

    fn messages(project: &TempProject) -> Vec<(Severity, String, usize)> {
        let loaded = load_project(&project.path());
        CHECKS
            .iter()
            .flat_map(|check| check(&loaded))
            .map(|finding| (finding.severity, finding.message, finding.line))
            .collect()
    }

    #[test]
    fn check_all_must_run_check() {
        let project = TempProject::new();
        project.write(
            "Makefile",
            "dev:\n\t./run\ncheck:\n\tpytest\n\tpristine check .\n\ncheck-all: slow\n\tpytest -m slow\nslow:\n\t$(MAKE) -C web check\n",
        );
        assert_eq!(
            messages(&project),
            vec![(
                Severity::Error,
                "'check-all' does not run 'check'; list it as a prerequisite ('check-all: check ...') or call '$(MAKE) check' in its recipe".to_string(),
                7
            )]
        );
    }

    #[test]
    fn pristine_and_swallowed_exit_codes_are_required() {
        let project = TempProject::new();
        project.write("Makefile", "dev:\n\t./run\ncheck:\n\tpytest\ncheck-all: check\n");
        assert_eq!(
            messages(&project),
            vec![(
                Severity::Error,
                "make check does not run pristine; invoke 'pristine check' or 'pristine project' in make check"
                    .to_string(),
                3
            )]
        );
        let project = TempProject::new();
        project.write(
            "Makefile",
            "dev:\n\t./run\ncheck:\n\tpristine check . || true\ncheck-all: check\n",
        );
        assert_eq!(
            messages(&project),
            vec![
                (
                    Severity::Error,
                    "make check swallows a non-zero exit code (leading '-' or '|| true' / '|| :' / '|| exit 0'); let every gate check fail the build".to_string(),
                    3
                ),
                (
                    Severity::Error,
                    "make check does not run pristine; invoke 'pristine check' or 'pristine project' in make check".to_string(),
                    3
                )
            ]
        );
    }

    #[test]
    fn omitted_quality_tools_are_reported() {
        let project = TempProject::new();
        project.write(
            "pyproject.toml",
            "[project]\nname = \"app\"\n[dependency-groups]\ndev = [\"ruff>=0.6\", \"mypy>=1.0\", \"flake8>=7\"]\n",
        );
        project.write(
            "Makefile",
            "dev:\n\t./dev\ncheck: lint\n\tmypy .\n\tpristine check .\ncheck-all: check\nlint:\n\truff check .\nquality:\n\tflake8 .\n",
        );
        let findings = messages(&project);
        assert_eq!(
            findings,
            vec![(
                Severity::Error,
                "make check does not run the configured flake8 linter declared in Makefile target 'quality'"
                    .to_string(),
                9
            )]
        );
    }

    #[test]
    fn bare_vitest_is_flagged() {
        let project = TempProject::new();
        project.write(
            "Makefile",
            "dev:\n\t./dev\ncheck:\n\tvitest\n\tpristine check .\ncheck-all: check\n",
        );
        let finding = messages(&project).pop().expect("vitest finding");
        assert!(finding.1.starts_with("make check runs vitest without 'run'"));
    }
}
