//! PROJ-3 strict-mode probes and contract exclude shortfalls.

use rustc_hash::FxHashSet;

use crate::project::automation::{CHECK_ID, FastGate, declares, fast_gate, is_configured, is_typescript};
use crate::project::commands::shell::program_calls;
use crate::project::contract::load_contract;
use crate::project::repository::loading::Project;
use crate::project::repository::tools::{Ecosystem, Role, TOOLS};
use crate::project::strictness::annotations::enforcement::python_annotations;
use crate::project::strictness::linting::biome::biome_shortfall;
use crate::project::strictness::linting::ruff::ruff_shortfall;
use crate::project::strictness::linting::typescript::eslint_shortfall;
use crate::project::strictness::python_strictness::PYTHON_PROBES;
use crate::project::strictness::strictness::{Arguments, Probe, unverified_finding};
use crate::project::strictness::typescript_strictness::{TYPESCRIPT_PROBES, typescript_advisories};
use crate::reports::findings::{Finding, Severity};

const BROAD_CONTRACT_EXCLUDES: &[&str] = &[
    "*", "**", "**/*.py", "**/*.ts", "**/*.tsx", "**/*.js", "src", "src/*", "src/**", "app", "app/*", "app/**",
];

/// All strictness probes in Python-then-TypeScript order.
fn all_probes() -> Vec<(&'static str, Probe)> {
    let mut probes: Vec<(&'static str, Probe)> = PYTHON_PROBES.iter().map(|(name, probe)| (*name, *probe)).collect();
    probes.extend(TYPESCRIPT_PROBES.iter().map(|(name, probe)| (*name, *probe)));
    probes
}

fn probed_names() -> Vec<&'static str> {
    all_probes().into_iter().map(|(name, _)| name).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Applies {
    EveryProject,
    TypeScript,
}

const APPLIES: &[(Ecosystem, Applies)] = &[
    (Ecosystem::Python, Applies::EveryProject),
    (Ecosystem::JavaScript, Applies::TypeScript),
];

fn applies(project: &Project, ecosystem: Ecosystem) -> bool {
    match APPLIES
        .iter()
        .find(|(known, _)| *known == ecosystem)
        .map(|(_, applies)| applies)
    {
        Some(Applies::EveryProject) => true,
        Some(Applies::TypeScript) => is_typescript(project, project.manifests(ecosystem)),
        None => false,
    }
}

fn gate_calls(commands: impl IntoIterator<Item = String>) -> Vec<(String, Arguments)> {
    let names = probed_names();
    let mut grouped: Vec<(String, Arguments)> = Vec::new();
    for command in commands {
        for (name, arguments) in program_calls(&command, &names) {
            let Some(tool) = TOOLS.iter().find(|tool| tool.name == name) else {
                continue;
            };
            if !tool.test(Role::TypeChecker, &arguments) {
                continue;
            }
            match grouped.iter_mut().find(|(grouped_name, _)| *grouped_name == name) {
                Some((_, calls)) => calls.push(arguments),
                None => grouped.push((name, vec![arguments])),
            }
        }
    }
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
    let names: Vec<&'static str> = all_probes()
        .into_iter()
        .filter(|(name, _)| {
            TOOLS
                .iter()
                .find(|tool| tool.name == *name)
                .is_some_and(|tool| tool.ecosystem == ecosystem)
        })
        .map(|(name, _)| name)
        .collect();
    let runs = gate.is_some_and(|gate| {
        TOOLS
            .iter()
            .filter(|tool| tool.ecosystem == ecosystem)
            .any(|tool| gate.invocations.contains(&(tool.name.to_string(), Role::TypeChecker)))
    });
    if runs {
        return names
            .into_iter()
            .filter(|name| calls.iter().any(|(candidate, _)| candidate == name))
            .collect();
    }
    let declared: Vec<&'static str> = names
        .iter()
        .copied()
        .filter(|name| {
            TOOLS
                .iter()
                .find(|tool| tool.name == *name)
                .is_some_and(|tool| declares(manifest, tool))
        })
        .collect();
    if !declared.is_empty() {
        return declared;
    }
    let entries: FxHashSet<String> = project.entries.iter().cloned().collect();
    names
        .into_iter()
        .filter(|name| {
            TOOLS
                .iter()
                .find(|tool| tool.name == *name)
                .is_some_and(|tool| is_configured(tool, std::slice::from_ref(manifest), &entries))
        })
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

fn strict_type_checking(project: &Project) -> Vec<Finding> {
    let gate = fast_gate(project);
    let calls = gate_calls(gate.as_ref().map_or_else(Vec::new, |gate| gate.commands.clone()));
    let mut names: Vec<&'static str> = Vec::new();
    for (ecosystem, _) in APPLIES {
        names.extend(probed_checkers(project, *ecosystem, gate.as_ref(), &calls));
    }
    let mut findings: Vec<Finding> = Vec::new();
    let mut seen: FxHashSet<Finding> = FxHashSet::default();
    for name in names {
        if let Some(finding) = probe_finding(project, name, calls_for(&calls, name)) {
            if seen.insert(finding.clone()) {
                findings.push(finding);
            }
        }
    }
    findings
}

fn typescript_strict_advisories(project: &Project) -> Vec<Finding> {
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

fn contract_exclude_shortfall(project: &Project) -> Vec<Finding> {
    let Ok(contract) = load_contract(&project.root) else {
        return Vec::new();
    };
    let Some(source_path) = contract.source_path else {
        return Vec::new();
    };
    let broad: Vec<&String> = contract
        .exclude
        .iter()
        .filter(|pattern| BROAD_CONTRACT_EXCLUDES.contains(&pattern.trim().trim_end_matches('/')))
        .collect();
    if broad.is_empty() {
        return Vec::new();
    }
    let joined = broad
        .iter()
        .map(|pattern| pattern.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    vec![Finding::code(
        source_path,
        1,
        CHECK_ID,
        Severity::Error,
        format!(
            "pristine contract excludes broad source patterns ({joined}); restrict exclude to generated or vendored paths"
        ),
    )]
}

pub const CHECKS: &[fn(&Project) -> Vec<Finding>] = &[
    strict_type_checking,
    typescript_strict_advisories,
    contract_exclude_shortfall,
    ruff_shortfall,
    eslint_shortfall,
    biome_shortfall,
    python_annotations,
];
