//! PROJ-3: configured quality tools and whether `make check` runs them.

use std::collections::BTreeMap;

use rustc_hash::FxHashSet;

use crate::project::commands::shell::{guarded_program_calls, program_calls, with_package_scripts};
use crate::project::repository::loading::Project;
use crate::project::repository::makefile::{FAST_GATE, Makefile, reach};
use crate::project::repository::makefile_syntax::Rule;
use crate::project::repository::manifests::Manifest;
use crate::project::repository::paths::{component_match, has_wildcard};
use crate::project::repository::tools::{Ecosystem, Role, TOOLS, Tool};
use crate::reports::findings::{Finding, Severity};

pub const CHECK_ID: &str = "PROJ-3";
const TYPESCRIPT_CONFIG: &str = "tsconfig.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Applies {
    EveryProject,
    TypeScript,
}

struct Requirement {
    ecosystem: Ecosystem,
    role: Role,
    applies: Applies,
}

const REQUIREMENTS: &[Requirement] = &[
    Requirement {
        ecosystem: Ecosystem::Python,
        role: Role::Formatter,
        applies: Applies::EveryProject,
    },
    Requirement {
        ecosystem: Ecosystem::Python,
        role: Role::Linter,
        applies: Applies::EveryProject,
    },
    Requirement {
        ecosystem: Ecosystem::Python,
        role: Role::TypeChecker,
        applies: Applies::EveryProject,
    },
    Requirement {
        ecosystem: Ecosystem::JavaScript,
        role: Role::Formatter,
        applies: Applies::EveryProject,
    },
    Requirement {
        ecosystem: Ecosystem::JavaScript,
        role: Role::Linter,
        applies: Applies::EveryProject,
    },
    Requirement {
        ecosystem: Ecosystem::JavaScript,
        role: Role::TypeChecker,
        applies: Applies::TypeScript,
    },
    Requirement {
        ecosystem: Ecosystem::Python,
        role: Role::Architecture,
        applies: Applies::TypeScript,
    },
    Requirement {
        ecosystem: Ecosystem::JavaScript,
        role: Role::Architecture,
        applies: Applies::TypeScript,
    },
];

fn requirement_applies(requirement: &Requirement, project: &Project, manifests: &[Manifest]) -> bool {
    match (requirement.role, requirement.applies) {
        (Role::Architecture, _) => has_architecture_contract(project, manifests),
        (_, Applies::EveryProject) => true,
        (_, Applies::TypeScript) => is_typescript(project, manifests),
    }
}

fn run_description(role: Role) -> &'static str {
    match role {
        Role::Formatter => "the formatter in check mode, verifying formatting without rewriting files",
        Role::Linter => "the linter",
        Role::TypeChecker => "the type checker",
        Role::Architecture => "the architecture contract checker",
    }
}

/// True when the project carries TypeScript sources or configuration.
pub fn is_typescript(project: &Project, manifests: &[Manifest]) -> bool {
    project.entries.contains(TYPESCRIPT_CONFIG)
        || manifests
            .iter()
            .any(|manifest| manifest.dependencies.contains("typescript"))
        || project.file_names().contains(TYPESCRIPT_CONFIG)
}

pub fn declares(manifest: &Manifest, tool: &Tool) -> bool {
    manifest.declares(tool)
}

fn matches_config(pattern: &str, file_names: &FxHashSet<String>) -> bool {
    if !has_wildcard(pattern) {
        return file_names.contains(pattern);
    }
    file_names.iter().any(|name| component_match(name, pattern))
}

pub fn is_configured(tool: &Tool, manifests: &[Manifest], file_names: &FxHashSet<String>) -> bool {
    tool.config_files
        .iter()
        .any(|pattern| matches_config(pattern, file_names))
        || manifests.iter().any(|manifest| declares(manifest, tool))
}

fn has_architecture_contract(project: &Project, manifests: &[Manifest]) -> bool {
    let file_names = project.file_names();
    TOOLS
        .iter()
        .filter(|tool| tool.has_role(Role::Architecture))
        .any(|tool| is_configured(tool, manifests, &file_names))
}

/// Signature of tools reached by the fast gate.
pub type Invocation = (String, Role);

#[derive(Debug, Clone)]
pub struct FastGate {
    pub rule: Rule,
    pub direct_commands: Vec<String>,
    pub commands: Vec<String>,
    pub invocations: FxHashSet<Invocation>,
}

/// Tool invocations declared by a sequence of recipe commands.
pub fn invocations(commands: impl IntoIterator<Item = String>) -> FxHashSet<Invocation> {
    let names = tool_names();
    let mut found: FxHashSet<Invocation> = FxHashSet::default();
    for command in commands {
        let mut calls = program_calls(&command, &names);
        calls.extend(guarded_program_calls(&command, &names));
        for (name, arguments) in calls {
            let Some(tool) = TOOLS.iter().find(|tool| tool.name == name) else {
                continue;
            };
            for role in Role::ALL {
                if tool.test(role, &arguments) {
                    found.insert((name.clone(), role));
                }
            }
        }
    }
    found
}

fn tool_names() -> Vec<&'static str> {
    TOOLS.iter().map(|tool| tool.name).collect()
}

/// The `check` target's commands and tool invocations, when it exists.
pub fn fast_gate(project: &Project) -> Option<FastGate> {
    let makefile: &Makefile = project.makefile.as_ref()?;
    let rule = makefile.rule(FAST_GATE)?.clone();
    let javascript = project.root_manifest(Ecosystem::JavaScript);
    let scripts: BTreeMap<String, String> = javascript.map(|manifest| manifest.scripts.clone()).unwrap_or_default();
    let reached = reach(makefile, FAST_GATE);
    let direct = reached.commands;
    let commands = with_package_scripts(direct.iter().cloned(), &scripts);
    let invocations = invocations(commands.clone());
    Some(FastGate {
        rule,
        direct_commands: direct,
        commands,
        invocations,
    })
}

fn unmet(project: &Project, requirement: &Requirement, gate: Option<&FastGate>) -> Vec<Finding> {
    let Some(manifest) = project.root_manifest(requirement.ecosystem) else {
        return Vec::new();
    };
    let manifests = project.manifests(requirement.ecosystem);
    if !requirement_applies(requirement, project, manifests) {
        return Vec::new();
    }
    let candidates: Vec<&Tool> = TOOLS
        .iter()
        .filter(|tool| tool.ecosystem == requirement.ecosystem && tool.has_role(requirement.role))
        .collect();
    if let Some(gate) = gate {
        if candidates
            .iter()
            .any(|tool| gate.invocations.contains(&(tool.name.to_string(), requirement.role)))
        {
            return Vec::new();
        }
    }
    let file_names = project.file_names();
    let configured: Vec<&str> = candidates
        .iter()
        .filter(|tool| is_configured(tool, manifests, &file_names))
        .map(|tool| tool.name)
        .collect();
    if configured.is_empty() {
        let names: Vec<&str> = candidates.iter().map(|tool| tool.name).collect();
        return vec![Finding::code(
            project.shown(&manifest.path),
            1,
            CHECK_ID,
            Severity::Error,
            format!(
                "no {} {} configured; declare one of {} and run it in make check",
                requirement.ecosystem.as_str(),
                requirement.role.as_str(),
                names.join(", ")
            ),
        )];
    }
    let Some(gate) = gate else {
        return Vec::new();
    };
    vec![Finding::code(
        project.shown(&gate.rule.path),
        gate.rule.line,
        CHECK_ID,
        Severity::Error,
        format!(
            "make check does not run {} (configured: {})",
            run_description(requirement.role),
            configured.join(", ")
        ),
    )]
}

fn automated_quality_checks(project: &Project) -> Vec<Finding> {
    let gate = fast_gate(project);
    REQUIREMENTS
        .iter()
        .flat_map(|requirement| unmet(project, requirement, gate.as_ref()))
        .collect()
}

pub const CHECKS: &[fn(&Project) -> Vec<Finding>] = &[automated_quality_checks];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::repository::loading::load_project;
    use crate::project::tests_support::TempProject;

    const PYPROJECT: &str = "[project]\nname = \"app\"\nrequires-python = \">=3.13\"\n[dependency-groups]\ndev = [\"ruff>=0.6\", \"mypy>=1.0\"]\n";
    const MAKEFILE: &str =
        "dev:\n\t./run\ncheck:\n\truff check .\n\truff format --check .\n\tmypy --strict .\ncheck-all: check\n";

    #[test]
    fn configured_tools_must_run_in_make_check() {
        let project = TempProject::new();
        project.write("pyproject.toml", PYPROJECT);
        project.write("Makefile", MAKEFILE);
        let loaded = load_project(&project.path());
        assert!(CHECKS.iter().flat_map(|check| check(&loaded)).next().is_none());
    }

    #[test]
    fn formatter_must_run_in_check_mode() {
        let project = TempProject::new();
        project.write("pyproject.toml", PYPROJECT);
        project.write(
            "Makefile",
            "dev:\n\t./run\ncheck:\n\truff check .\n\truff format .\n\tmypy --strict .\ncheck-all: check\n",
        );
        let loaded = load_project(&project.path());
        let messages: Vec<String> = CHECKS
            .iter()
            .flat_map(|check| check(&loaded))
            .map(|finding| finding.message)
            .collect();
        assert_eq!(
            messages,
            vec![
                "make check does not run the formatter in check mode, verifying formatting without rewriting files (configured: ruff)"
            ]
        );
    }

    #[test]
    fn projects_without_tools_report_missing_configuration() {
        let project = TempProject::new();
        project.write("pyproject.toml", "[project]\nname = \"app\"\n");
        let loaded = load_project(&project.path());
        let messages: Vec<String> = CHECKS
            .iter()
            .flat_map(|check| check(&loaded))
            .map(|finding| finding.message.split(';').next().unwrap_or("").to_string())
            .collect();
        assert_eq!(
            messages,
            vec![
                "no Python formatter configured",
                "no Python linter configured",
                "no Python type checker configured"
            ]
        );
    }
}
