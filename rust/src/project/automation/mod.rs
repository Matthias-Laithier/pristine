use std::collections::BTreeMap;

use rustc_hash::FxHashSet;

use crate::project::commands::shell::{guarded_program_calls, program_calls, with_package_scripts};
use crate::project::repository::loading::Project;
use crate::project::repository::makefile::{FAST_GATE, Makefile, reach};
use crate::project::repository::makefile_syntax::Rule;
use crate::project::repository::tools::{Ecosystem, Role, TOOLS, tool};

mod requirements;

pub use requirements::{CHECK_ID, automated_quality_checks, declares, is_configured, is_typescript};

pub type Invocation = (String, Role);
#[derive(Debug, Clone)]
pub struct FastGate {
    pub rule: Rule,
    pub direct_commands: Vec<String>,
    pub commands: Vec<String>,
    pub invocations: FxHashSet<Invocation>,
}
fn record_invocations(name: &str, arguments: &[String], found: &mut FxHashSet<Invocation>) {
    let Some(tool) = tool(name) else {
        return;
    };
    for role in Role::ALL {
        if tool.test(role, arguments) {
            found.insert((name.to_string(), role));
        }
    }
}
pub fn invocations(commands: impl IntoIterator<Item = String>) -> FxHashSet<Invocation> {
    let names = tool_names();
    let mut found = FxHashSet::default();
    for command in commands {
        let calls = program_calls(&command, &names)
            .into_iter()
            .chain(guarded_program_calls(&command, &names));
        for (name, arguments) in calls {
            record_invocations(&name, &arguments, &mut found);
        }
    }
    found
}
fn tool_names() -> Vec<&'static str> {
    TOOLS.iter().map(|tool| tool.name).collect()
}
pub(crate) fn package_scripts(project: &Project) -> BTreeMap<String, String> {
    project
        .root_manifest(Ecosystem::JavaScript)
        .map(|manifest| manifest.scripts.clone())
        .unwrap_or_default()
}
pub fn fast_gate(project: &Project) -> Option<FastGate> {
    let makefile: &Makefile = project.makefile.as_ref()?;
    let rule = makefile.rule(FAST_GATE)?.clone();
    let scripts = package_scripts(project);
    let direct = reach(makefile, FAST_GATE).commands;
    let commands = with_package_scripts(direct.iter().cloned(), &scripts);
    let invocations = invocations(commands.clone());
    Some(FastGate {
        rule,
        direct_commands: direct,
        commands,
        invocations,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::tests_support::{TempProject, messages};

    const PYPROJECT: &str = "[project]\nname = \"app\"\nrequires-python = \">=3.13\"\n[dependency-groups]\ndev = [\"ruff>=0.6\", \"mypy>=1.0\"]\n";
    const MAKEFILE: &str =
        "dev:\n\t./run\ncheck:\n\truff check .\n\truff format --check .\n\tmypy --strict .\ncheck-all: check\n";
    #[test]
    fn configured_tools_must_run_in_make_check() {
        let project = TempProject::with_files(&[("pyproject.toml", PYPROJECT), ("Makefile", MAKEFILE)]);
        assert!(messages(&project, automated_quality_checks).is_empty());
        let project = TempProject::new();
        project.write("pyproject.toml", PYPROJECT);
        project.write(
            "Makefile",
            "dev:\n\t./run\ncheck:\n\truff check .\n\truff format .\n\tmypy --strict .\ncheck-all: check\n",
        );
        assert_eq!(
            messages(&project, automated_quality_checks),
            vec![
                "make check does not run the formatter in check mode, verifying formatting without rewriting files (configured: ruff)"
            ]
        );
    }
    #[test]
    fn projects_without_tools_report_missing_configuration() {
        let project = TempProject::with_files(&[("pyproject.toml", "[project]\nname = \"app\"\n")]);
        let messages: Vec<String> = messages(&project, automated_quality_checks)
            .iter()
            .map(|message| message.split(';').next().unwrap_or("").to_string())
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
    #[test]
    fn cargo_requirements_are_enforced() {
        let project = TempProject::with_files(&[
            ("Cargo.toml", "[package]\nname = \"app\"\n"),
            ("Makefile", "check:\n\tcargo fmt\n"),
        ]);
        assert_eq!(
            messages(&project, automated_quality_checks),
            vec![
                "make check does not run the formatter in check mode, verifying formatting without rewriting files (configured: cargo)",
                "make check does not run the linter (configured: cargo)"
            ]
        );
        let project = TempProject::with_files(&[("Cargo.toml", "[package]\nname = \"app\"\n")]);
        project.write(
            "Makefile",
            "check:\n\tcargo fmt --check\n\tcargo clippy -- -D warnings\n",
        );
        assert!(messages(&project, automated_quality_checks).is_empty());
    }
}
