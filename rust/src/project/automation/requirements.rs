use rustc_hash::FxHashSet;

use super::{FastGate, fast_gate};
use crate::project::repository::loading::Project;
use crate::project::repository::manifests::Manifest;
use crate::project::repository::paths::{component_match, has_wildcard};
use crate::project::repository::tools::{Ecosystem, Role, TOOLS, Tool};
use crate::reports::findings::{Finding, Severity};

pub const CHECK_ID: &str = "PROJ-3";
const TYPESCRIPT_CONFIG: &str = "tsconfig.json";
const EVERY: Applies = Applies::EveryProject;
const TYPESCRIPT: Applies = Applies::TypeScript;
const REQUIREMENTS: &[Requirement] = &[
    Requirement::new(Ecosystem::Python, Role::Formatter, EVERY),
    Requirement::new(Ecosystem::Python, Role::Linter, EVERY),
    Requirement::new(Ecosystem::Python, Role::TypeChecker, EVERY),
    Requirement::new(Ecosystem::JavaScript, Role::Formatter, EVERY),
    Requirement::new(Ecosystem::JavaScript, Role::Linter, EVERY),
    Requirement::new(Ecosystem::JavaScript, Role::TypeChecker, TYPESCRIPT),
    Requirement::new(Ecosystem::Rust, Role::Formatter, EVERY),
    Requirement::new(Ecosystem::Rust, Role::Linter, EVERY),
    Requirement::new(Ecosystem::Python, Role::Architecture, TYPESCRIPT),
    Requirement::new(Ecosystem::JavaScript, Role::Architecture, TYPESCRIPT),
];
pub const CHECKS: &[fn(&Project) -> Vec<Finding>] = &[automated_quality_checks];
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
impl Requirement {
    const fn new(ecosystem: Ecosystem, role: Role, applies: Applies) -> Self {
        Self {
            ecosystem,
            role,
            applies,
        }
    }
}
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
    (tool.name == "cargo" && !manifests.is_empty())
        || tool
            .config_files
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
fn candidate_tools(requirement: &Requirement) -> Vec<&'static Tool> {
    TOOLS
        .iter()
        .filter(|tool| tool.ecosystem == requirement.ecosystem && tool.has_role(requirement.role))
        .collect()
}
fn gate_runs(candidates: &[&Tool], role: Role, gate: Option<&FastGate>) -> bool {
    let Some(gate) = gate else {
        return false;
    };
    candidates
        .iter()
        .any(|tool| gate.invocations.contains(&(tool.name.to_string(), role)))
}
fn configured_names(candidates: &[&Tool], manifests: &[Manifest], files: &FxHashSet<String>) -> Vec<&'static str> {
    candidates
        .iter()
        .filter(|tool| is_configured(tool, manifests, files))
        .map(|tool| tool.name)
        .collect()
}
fn missing_configuration(project: &Project, path: &str, requirement: &Requirement, candidates: &[&Tool]) -> Finding {
    let names = candidates.iter().map(|tool| tool.name).collect::<Vec<_>>().join(", ");
    Finding::code(
        project.shown(path),
        1,
        CHECK_ID,
        Severity::Error,
        format!(
            "no {} {} configured; declare one of {names} and run it in make check",
            requirement.ecosystem.as_str(),
            requirement.role.as_str()
        ),
    )
}
fn gate_shortfall(project: &Project, gate: &FastGate, requirement: &Requirement, configured: &[&str]) -> Finding {
    Finding::code(
        project.shown(&gate.rule.path),
        gate.rule.line,
        CHECK_ID,
        Severity::Error,
        format!(
            "make check does not run {} (configured: {})",
            run_description(requirement.role),
            configured.join(", ")
        ),
    )
}
fn unmet(project: &Project, requirement: &Requirement, gate: Option<&FastGate>) -> Vec<Finding> {
    let Some(manifest) = project.root_manifest(requirement.ecosystem) else {
        return Vec::new();
    };
    let manifests = project.manifests(requirement.ecosystem);
    if !requirement_applies(requirement, project, manifests) {
        return Vec::new();
    }
    let candidates = candidate_tools(requirement);
    if gate_runs(&candidates, requirement.role, gate) {
        return Vec::new();
    }
    let configured = configured_names(&candidates, manifests, &project.file_names());
    if configured.is_empty() {
        return vec![missing_configuration(project, &manifest.path, requirement, &candidates)];
    }
    gate.map_or_else(Vec::new, |gate| {
        vec![gate_shortfall(project, gate, requirement, &configured)]
    })
}
fn automated_quality_checks(project: &Project) -> Vec<Finding> {
    let gate = fast_gate(project);
    REQUIREMENTS
        .iter()
        .flat_map(|requirement| unmet(project, requirement, gate.as_ref()))
        .collect()
}
