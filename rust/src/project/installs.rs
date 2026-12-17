//! PROJ-4: installs that can rewrite lockfiles.

use std::collections::BTreeMap;

use rustc_hash::FxHashSet;

use crate::project::commands::shell::{positionals, program_calls, with_package_scripts};
use crate::project::repository::loading::Project;
use crate::project::repository::makefile::Makefile;
use crate::project::repository::makefile_syntax::Rule;
use crate::project::repository::tools::Ecosystem;
use crate::reports::findings::{Finding, Severity};

pub const CHECK_ID: &str = "PROJ-4";
const NPM_LOCKFILES: &[&str] = &["package-lock.json", "npm-shrinkwrap.json"];
const UV_FROZEN_VARIABLES: &[&str] = &["UV_FROZEN", "UV_LOCKED"];
const GLOBAL_OPTIONS: &[&str] = &["-g", "--global"];
const NPM_LOCK_BYPASS_OPTIONS: &[&str] = &["-g", "--global", "--no-save", "--no-package-lock"];

type Applies = fn(&Project, &[String]) -> bool;

struct Installer {
    program: &'static str,
    unfrozen_form: &'static str,
    commands: &'static [&'static str],
    frozen_options: &'static [&'static str],
    frozen_form: &'static str,
    applies: Applies,
}

fn uv_applies(project: &Project, _: &[String]) -> bool {
    match &project.makefile {
        None => true,
        Some(makefile) => !UV_FROZEN_VARIABLES
            .iter()
            .any(|name| makefile.variables.contains_key(*name)),
    }
}

fn npm_applies(project: &Project, arguments: &[String]) -> bool {
    !project.files_named(NPM_LOCKFILES).is_empty()
        && positionals(arguments).len() == 1
        && !arguments
            .iter()
            .any(|argument| NPM_LOCK_BYPASS_OPTIONS.contains(&argument.as_str()))
}

fn project_install(_: &Project, arguments: &[String]) -> bool {
    positionals(arguments).len() <= 1
        && !arguments
            .iter()
            .any(|argument| GLOBAL_OPTIONS.contains(&argument.as_str()))
}

const INSTALLERS: &[Installer] = &[
    Installer {
        program: "uv",
        unfrozen_form: "uv sync",
        commands: &["sync"],
        frozen_options: &["--locked", "--frozen"],
        frozen_form: "uv sync --locked",
        applies: uv_applies,
    },
    Installer {
        program: "npm",
        unfrozen_form: "npm install",
        commands: &["install", "i"],
        frozen_options: &[],
        frozen_form: "npm ci",
        applies: npm_applies,
    },
    Installer {
        program: "pnpm",
        unfrozen_form: "pnpm install",
        commands: &["install", "i"],
        frozen_options: &["--frozen-lockfile"],
        frozen_form: "pnpm install --frozen-lockfile",
        applies: project_install,
    },
    Installer {
        program: "yarn",
        unfrozen_form: "yarn install",
        commands: &["install", ""],
        frozen_options: &["--immutable", "--frozen-lockfile"],
        frozen_form: "yarn install --immutable",
        applies: project_install,
    },
];
const INSTALLER_NAMES: &[&str] = &["uv", "npm", "pnpm", "yarn"];

fn unfrozen_install(project: &Project, command: &str) -> Option<&'static Installer> {
    for (program, arguments) in program_calls(command, INSTALLER_NAMES) {
        let Some(installer) = INSTALLERS.iter().find(|installer| installer.program == program) else {
            continue;
        };
        let subcommand = if arguments.is_empty() {
            Some("")
        } else {
            arguments
                .iter()
                .map(String::as_str)
                .find(|argument| !argument.starts_with('-'))
        };
        let frozen = arguments.iter().any(|argument| {
            let name = argument.split('=').next().unwrap_or(argument);
            installer.frozen_options.contains(&name)
        });
        if subcommand.is_some_and(|name| installer.commands.contains(&name))
            && !frozen
            && (installer.applies)(project, &arguments)
        {
            return Some(installer);
        }
    }
    None
}

fn rule_findings(
    project: &Project,
    makefile: &Makefile,
    rule: &Rule,
    scripts: &BTreeMap<String, String>,
) -> Vec<Finding> {
    let commands = with_package_scripts(rule.recipe.iter().map(|line| makefile.expand(line)), scripts);
    let mut installers: Vec<&'static Installer> = Vec::new();
    for command in &commands {
        if let Some(found) = unfrozen_install(project, command) {
            if !installers.iter().any(|installer| installer.program == found.program) {
                installers.push(found);
            }
        }
    }
    if installers.is_empty() {
        return Vec::new();
    }
    let path = project.shown(&rule.path);
    installers
        .into_iter()
        .map(|installer| {
            Finding::code(
                path.clone(),
                rule.line,
                CHECK_ID,
                Severity::Error,
                format!(
                    "'{}' can rewrite the lockfile; install in frozen mode with '{}'",
                    installer.unfrozen_form, installer.frozen_form
                ),
            )
        })
        .collect()
}

fn unfrozen_installs(project: &Project) -> Vec<Finding> {
    let Some(makefile) = &project.makefile else {
        return Vec::new();
    };
    let scripts: BTreeMap<String, String> = project
        .root_manifest(Ecosystem::JavaScript)
        .map(|manifest| manifest.scripts.clone())
        .unwrap_or_default();
    let mut seen: FxHashSet<usize> = FxHashSet::default();
    let mut findings = Vec::new();
    for (index, rule) in makefile.rules.iter().enumerate() {
        if seen.insert(index) {
            findings.extend(rule_findings(project, makefile, rule, &scripts));
        }
    }
    findings
}

pub const CHECKS: &[fn(&Project) -> Vec<Finding>] = &[unfrozen_installs];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::repository::loading::load_project;
    use crate::project::tests_support::TempProject;

    const CONTRACT: &str = "dev:\n\t./run\ncheck:\n\t./test\ncheck-all: check\n";

    fn install_messages(project: &TempProject) -> Vec<(Severity, String)> {
        let loaded = load_project(&project.path());
        CHECKS
            .iter()
            .flat_map(|check| check(&loaded))
            .map(|finding| (finding.severity, finding.message))
            .collect()
    }

    #[test]
    fn unfrozen_installs_are_errors() {
        for (recipe, extra, unfrozen, frozen) in [
            ("uv sync --project app", None, "uv sync", "uv sync --locked"),
            (
                "cd web && npm install",
                Some(("web/package-lock.json", "{}")),
                "npm install",
                "npm ci",
            ),
            ("pnpm i --prod", None, "pnpm install", "pnpm install --frozen-lockfile"),
            ("yarn", None, "yarn install", "yarn install --immutable"),
        ] {
            let project = TempProject::new();
            project.write("Makefile", &format!("{CONTRACT}install:\n\t{recipe}\n"));
            if let Some((path, content)) = extra {
                project.write(path, content);
            }
            assert_eq!(
                install_messages(&project),
                vec![(
                    Severity::Error,
                    format!("'{unfrozen}' can rewrite the lockfile; install in frozen mode with '{frozen}'")
                )]
            );
        }
    }

    #[test]
    fn frozen_install_forms_pass() {
        for (recipe, extra) in [
            ("uv sync --locked", None),
            ("uv sync --frozen --all-extras", None),
            ("npm install", None),
            ("npm ci", Some(("package-lock.json", "{}"))),
            ("npm install -g corepack", Some(("package-lock.json", "{}"))),
            ("pnpm install --frozen-lockfile", None),
            ("yarn install --immutable", None),
            ("yarn add left-pad", None),
            ("yarn --version", None),
        ] {
            let project = TempProject::new();
            project.write("Makefile", &format!("{CONTRACT}install:\n\t{recipe}\n"));
            if let Some((path, content)) = extra {
                project.write(path, content);
            }
            assert!(install_messages(&project).is_empty(), "{recipe}");
        }
    }

    #[test]
    fn frozen_environment_variable_and_package_scripts_are_honoured() {
        let project = TempProject::new();
        project.write(
            "Makefile",
            &format!("export UV_FROZEN := 1\n{CONTRACT}install:\n\tuv sync\n"),
        );
        assert!(install_messages(&project).is_empty());

        let project = TempProject::new();
        project.write(
            "package.json",
            "{\"engines\":{\"node\":\"22\"},\"scripts\":{\"setup\":\"pnpm install && pnpm build\"}}",
        );
        project.write("Makefile", &format!("{CONTRACT}install:\n\tpnpm run setup\n"));
        assert_eq!(
            install_messages(&project),
            vec![(
                Severity::Error,
                "'pnpm install' can rewrite the lockfile; install in frozen mode with 'pnpm install --frozen-lockfile'"
                    .to_string()
            )]
        );
    }
}
