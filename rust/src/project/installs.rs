use std::collections::BTreeMap;

use crate::project::automation::package_scripts;
use crate::project::commands::shell::{positionals, program_calls, with_package_scripts};
use crate::project::repository::loading::Project;
use crate::project::repository::makefile::Makefile;
use crate::project::repository::makefile_syntax::Rule;
use crate::reports::findings::{Finding, Severity};

pub const CHECK_ID: &str = "PROJ-4";
pub const CHECKS: &[fn(&Project) -> Vec<Finding>] = &[unfrozen_installs];
const NPM_LOCKFILES: &[&str] = &["package-lock.json", "npm-shrinkwrap.json"];
const GLOBAL_OPTIONS: &[&str] = &["-g", "--global"];
const NPM_LOCK_BYPASS_OPTIONS: &[&str] = &["-g", "--global", "--no-save", "--no-package-lock"];
const LOCKED: &[&str] = &["--locked", "--frozen"];
const FROZEN: &[&str] = &["--frozen-lockfile"];
const YARN_FROZEN: &[&str] = &["--immutable", "--frozen-lockfile"];
const INSTALLERS: &[Installer] = &[
    Installer::new("uv", "uv sync", &["sync"], LOCKED, uv_applies),
    Installer::new("npm", "npm install", &["install", "i"], &[], npm_applies),
    Installer::new("pnpm", "pnpm install", &["install", "i"], FROZEN, project_install),
    Installer::new("yarn", "yarn install", &["install", ""], YARN_FROZEN, project_install),
    Installer::new("cargo", "cargo build", &["build"], LOCKED, cargo_applies),
    Installer::new("cargo", "cargo test", &["test"], LOCKED, cargo_applies),
    Installer::new("cargo", "cargo check", &["check"], LOCKED, cargo_applies),
    Installer::new("cargo", "cargo clippy", &["clippy"], LOCKED, cargo_applies),
];
fn installer_finding(path: &str, line: usize, installer: &Installer) -> Finding {
    Finding::code(
        path.to_string(),
        line,
        CHECK_ID,
        Severity::Error,
        format!(
            "'{}' can rewrite the lockfile; install in frozen mode with '{}'",
            installer.unfrozen_form,
            installer.frozen_form()
        ),
    )
}
fn push_unique(installers: &mut Vec<&'static Installer>, found: &'static Installer) {
    if !installers
        .iter()
        .any(|installer| installer.unfrozen_form == found.unfrozen_form)
    {
        installers.push(found);
    }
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
            push_unique(&mut installers, found);
        }
    }
    if installers.is_empty() {
        return Vec::new();
    }
    let path = project.shown(&rule.path);
    installers
        .into_iter()
        .map(|installer| installer_finding(&path, rule.line, installer))
        .collect()
}
fn unfrozen_installs(project: &Project) -> Vec<Finding> {
    let Some(makefile) = &project.makefile else {
        return Vec::new();
    };
    let scripts = package_scripts(project);
    makefile
        .rules
        .iter()
        .flat_map(|rule| rule_findings(project, makefile, rule, &scripts))
        .collect()
}
fn uv_applies(project: &Project, _: &[String]) -> bool {
    match &project.makefile {
        None => true,
        Some(makefile) => !["UV_FROZEN", "UV_LOCKED"]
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
fn cargo_applies(project: &Project, _: &[String]) -> bool {
    project.entries.contains("Cargo.toml") || !project.files_named(&["Cargo.toml"]).is_empty()
}
fn installer_for_call(program: &str, arguments: &[String]) -> Option<&'static Installer> {
    let subcommand = if arguments.is_empty() {
        Some("")
    } else {
        arguments
            .iter()
            .map(String::as_str)
            .find(|argument| !argument.starts_with('-'))
    };
    INSTALLERS.iter().find(|installer| {
        installer.program == program && subcommand.is_some_and(|name| installer.commands.contains(&name))
    })
}
pub(super) fn unfrozen_install(project: &Project, command: &str) -> Option<&'static Installer> {
    for (program, arguments) in program_calls(command, &["uv", "npm", "pnpm", "yarn", "cargo"]) {
        let Some(installer) = installer_for_call(&program, &arguments) else {
            continue;
        };
        let frozen = arguments.iter().any(|argument| {
            let name = argument.split('=').next().unwrap_or(argument);
            installer.frozen_options.contains(&name)
        });
        if !frozen && (installer.applies)(project, &arguments) {
            return Some(installer);
        }
    }
    None
}
pub(super) type Applies = fn(&Project, &[String]) -> bool;
pub(super) struct Installer {
    pub(super) program: &'static str,
    pub(super) unfrozen_form: &'static str,
    pub(super) commands: &'static [&'static str],
    pub(super) frozen_options: &'static [&'static str],
    pub(super) applies: Applies,
}
impl Installer {
    pub(super) const fn new(
        program: &'static str,
        unfrozen_form: &'static str,
        commands: &'static [&'static str],
        frozen_options: &'static [&'static str],
        applies: Applies,
    ) -> Self {
        Self {
            program,
            unfrozen_form,
            commands,
            frozen_options,
            applies,
        }
    }
    pub(super) fn frozen_form(&self) -> String {
        if self.program == "npm" {
            return "npm ci".to_string();
        }
        let option = self.frozen_options.first().copied().unwrap_or("");
        format!("{} {option}", self.unfrozen_form)
    }
}
#[cfg(test)]
mod tests {
    include!("tests/installs.rs");
}
