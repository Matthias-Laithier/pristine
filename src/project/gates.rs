use std::cmp::Ordering;

use rustc_hash::FxHashSet;

use crate::project::automation::{self, Invocation, package_scripts};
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
pub fn check_gates(project: &Project) -> Vec<Finding> {
    let mut findings = complete_gate_runs_fast_gate(project);
    findings.extend(omitted_checks(project));
    findings.extend(interactive_test_runners(project));
    findings.extend(swallowed_gate_failures(project));
    findings.extend(pristine_in_fast_gate(project));
    findings
}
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
fn invocation_order(left: &Invocation, right: &Invocation) -> Ordering {
    left.0.cmp(&right.0).then_with(|| left.1.as_str().cmp(right.1.as_str()))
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
        missing.sort_by(invocation_order);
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
    let scripts = package_scripts(project);
    let calls = test_runner_calls(&gate.direct_commands, &scripts);
    let mut reasons: Vec<&'static str> = Vec::new();
    for reason in calls.iter().filter_map(|call| hanging_reason(call)) {
        if !reasons.contains(&reason) {
            reasons.push(reason);
        }
    }
    let path = project.shown(&gate.rule.path);
    reasons
        .into_iter()
        .map(|reason| Finding::code(path.clone(), gate.rule.line, CHECK_ID, Severity::Error, reason))
        .collect()
}
fn pristine_arguments(command: &str) -> Vec<Vec<String>> {
    program_calls(command, PRISTINE_PROGRAMS)
        .into_iter()
        .chain(guarded_program_calls(command, PRISTINE_PROGRAMS))
        .map(|(_, arguments)| arguments)
        .collect()
}
fn checks_project(arguments: &[String]) -> bool {
    arguments
        .iter()
        .find(|argument| !argument.starts_with('-'))
        .is_some_and(|argument| PRISTINE_CHECK_ARGUMENTS.contains(&argument.as_str()))
}
fn pristine_in_fast_gate(project: &Project) -> Vec<Finding> {
    let Some(gate) = automation::fast_gate(project) else {
        return Vec::new();
    };
    let calls: Vec<Vec<String>> = gate
        .commands
        .iter()
        .flat_map(|command| pristine_arguments(command))
        .collect();
    if calls.iter().any(|arguments| checks_project(arguments)) {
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
#[cfg(test)]
mod tests {
    include!("tests/gates.rs");
}
