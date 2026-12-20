use rustc_hash::FxHashSet;

use crate::project::automation::{CHECK_ID, FastGate, declares, fast_gate, is_configured, is_typescript};
use crate::project::commands::shell::program_calls;
use crate::project::repository::loading::Project;
use crate::project::repository::manifests::Manifest;
use crate::project::repository::tools::{Ecosystem, Role, TOOLS, tool};
use crate::project::strictness::linting::shared::{Arguments, Probe, unverified_finding};
use crate::project::strictness::python_strictness::PYTHON_PROBES;
use crate::project::strictness::typescript_strictness::{TYPESCRIPT_PROBES, typescript_advisories};
use crate::reports::findings::{Finding, Severity};

const ECOSYSTEMS: &[Ecosystem] = &[Ecosystem::Python, Ecosystem::JavaScript];
fn all_probes() -> Vec<(&'static str, Probe)> {
    let mut probes: Vec<(&'static str, Probe)> = PYTHON_PROBES.iter().map(|(name, probe)| (*name, *probe)).collect();
    probes.extend(TYPESCRIPT_PROBES.iter().map(|(name, probe)| (*name, *probe)));
    probes
}
fn applies(project: &Project, ecosystem: Ecosystem) -> bool {
    if ecosystem == Ecosystem::Python {
        return true;
    }
    ecosystem == Ecosystem::JavaScript && is_typescript(project, project.manifests(ecosystem))
}
fn typechecker_call(name: String, arguments: Vec<String>) -> Option<(String, Vec<String>)> {
    let tool = tool(&name)?;
    tool.test(Role::TypeChecker, &arguments).then_some((name, arguments))
}
fn group_call(grouped: &mut Vec<(String, Arguments)>, name: String, arguments: Vec<String>) {
    match grouped.iter_mut().find(|(grouped_name, _)| *grouped_name == name) {
        Some((_, calls)) => calls.push(arguments),
        None => grouped.push((name, vec![arguments])),
    }
}
fn gate_calls(commands: impl IntoIterator<Item = String>) -> Vec<(String, Arguments)> {
    let names: Vec<&'static str> = all_probes().into_iter().map(|(name, _)| name).collect();
    let mut grouped = Vec::new();
    commands
        .into_iter()
        .flat_map(|command| program_calls(&command, &names))
        .filter_map(|(name, arguments)| typechecker_call(name, arguments))
        .for_each(|(name, arguments)| group_call(&mut grouped, name, arguments));
    grouped
}
fn calls_for<'a>(calls: &'a [(String, Arguments)], name: &str) -> &'a Arguments {
    static EMPTY: Vec<Vec<String>> = Vec::new();
    calls
        .iter()
        .find(|(candidate, _)| candidate == name)
        .map(|(_, arguments)| arguments)
        .unwrap_or(&EMPTY)
}
fn probe_names(ecosystem: Ecosystem) -> Vec<&'static str> {
    all_probes()
        .into_iter()
        .filter(|(name, _)| tool(name).is_some_and(|tool| tool.ecosystem == ecosystem))
        .map(|(name, _)| name)
        .collect()
}
fn gate_runs(ecosystem: Ecosystem, gate: Option<&FastGate>) -> bool {
    gate.is_some_and(|gate| {
        TOOLS
            .iter()
            .filter(|tool| tool.ecosystem == ecosystem)
            .any(|tool| gate.invocations.contains(&(tool.name.to_string(), Role::TypeChecker)))
    })
}
fn called_checkers(names: Vec<&'static str>, calls: &[(String, Arguments)]) -> Vec<&'static str> {
    names
        .into_iter()
        .filter(|name| calls.iter().any(|(candidate, _)| candidate == name))
        .collect()
}
fn declared_checkers(manifest: &Manifest, names: &[&'static str]) -> Vec<&'static str> {
    names
        .iter()
        .copied()
        .filter(|name| tool(name).is_some_and(|tool| declares(manifest, tool)))
        .collect()
}
fn configured_checkers(project: &Project, manifest: &Manifest, names: Vec<&'static str>) -> Vec<&'static str> {
    let entries: FxHashSet<String> = project.entries.iter().cloned().collect();
    names
        .into_iter()
        .filter(|name| tool(name).is_some_and(|tool| is_configured(tool, std::slice::from_ref(manifest), &entries)))
        .collect()
}
fn probed_checkers(
    project: &Project,
    ecosystem: Ecosystem,
    gate: Option<&FastGate>,
    calls: &[(String, Arguments)],
) -> Vec<&'static str> {
    let Some(manifest) = project.root_manifest(ecosystem) else {
        return Vec::new();
    };
    if !applies(project, ecosystem) {
        return Vec::new();
    }
    let names = probe_names(ecosystem);
    if gate_runs(ecosystem, gate) {
        return called_checkers(names, calls);
    }
    let declared = declared_checkers(manifest, &names);
    if !declared.is_empty() {
        return declared;
    }
    configured_checkers(project, manifest, names)
}
fn checker_names(project: &Project, gate: Option<&FastGate>, calls: &[(String, Arguments)]) -> Vec<&'static str> {
    ECOSYSTEMS
        .iter()
        .flat_map(|ecosystem| probed_checkers(project, *ecosystem, gate, calls))
        .collect()
}
fn probe_finding(project: &Project, name: &str, calls: &Arguments) -> Option<Finding> {
    let (_, probe) = all_probes().into_iter().find(|(candidate, _)| *candidate == name)?;
    match (probe.check)(project, calls) {
        Err(error) => Some(unverified_finding(
            project,
            &error.path,
            format!(
                "cannot verify that {} type-checks in strict mode: {}",
                probe.subject, error.reason
            ),
        )),
        Ok(None) => None,
        Ok(Some(shortfall)) => Some(Finding::code(
            project.shown(&shortfall.path),
            1,
            CHECK_ID,
            Severity::Error,
            format!(
                "{} does not type-check in strict mode; {}",
                probe.subject, shortfall.fix
            ),
        )),
    }
}
pub(crate) fn strict_type_checking(project: &Project) -> Vec<Finding> {
    let gate = fast_gate(project);
    let calls = gate_calls(gate.as_ref().map_or_else(Vec::new, |gate| gate.commands.clone()));
    let names = checker_names(project, gate.as_ref(), &calls);
    let mut seen: FxHashSet<Finding> = FxHashSet::default();
    names
        .into_iter()
        .filter_map(|name| probe_finding(project, name, calls_for(&calls, name)))
        .filter(|finding| seen.insert((*finding).clone()))
        .collect()
}
pub(crate) fn typescript_strict_advisories(project: &Project) -> Vec<Finding> {
    let Some(_manifest) = project.root_manifest(Ecosystem::JavaScript) else {
        return Vec::new();
    };
    if !is_typescript(project, project.manifests(Ecosystem::JavaScript)) {
        return Vec::new();
    }
    typescript_advisories(project)
        .into_iter()
        .map(|(path, message)| Finding::code(project.shown(&path), 1, CHECK_ID, Severity::Warning, message))
        .collect()
}
