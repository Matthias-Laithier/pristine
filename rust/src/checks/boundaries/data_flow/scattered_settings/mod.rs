//! SAFE-1: environment reads scattered outside config/settings modules.

pub mod branches;
pub mod python;
pub mod rules;
pub mod script;
pub mod timeline;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile};

pub const CHECK_ID: &str = rules::CHECK_ID;

fn mentions_environment(parsed: &ParsedFile) -> bool {
    let text = &parsed.text;
    match parsed.language {
        Language::Python => text.contains("env") || text.contains("_Environ"),
        language if language.is_script() => text.contains("env") || text.contains("ProcessEnv"),
        _ => true,
    }
}

fn check_scattered_settings(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.is_test || !mentions_environment(parsed) {
        return Vec::new();
    }
    let lines = match parsed.language {
        Language::Python => python::python_read_lines(parsed),
        language if language.is_script() => script::script_read_lines(parsed),
        _ => Vec::new(),
    };
    lines
        .into_iter()
        .map(|line| Finding::code(parsed.path.clone(), line, CHECK_ID, Severity::Warning, rules::MESSAGE))
        .collect()
}

pub const SCATTERED_SETTINGS: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Scattered Settings Reads",
    summary: "Python reads of app settings outside config/settings modules or folders and BaseSettings modules: \
              os.environ[...], os.environ.get/pop/setdefault, os.getenv, passing os.environ or proven env aliases to \
              non-subprocess non-settings calls, and UPPER_CASE lookups on env-map parameters or os.environ aliases. \
              Tests, pytest hooks, WSGI handlers, and OS process variables are exempt. JS/TS process.env and \
              node:process env reads, destructuring, forwarding proven env sources to non-subprocess non-settings \
              calls, and UPPER_CASE lookups on env-map parameters or process.env aliases outside config/settings \
              modules or folders and known tool *.config.* files; tests, .d.ts files, process variables, \
              NODE_ENV/NODE_OPTIONS/NEXT_RUNTIME, and framework public-env prefixes are exempt.",
    languages: CheckLanguages::All,
    run: check_scattered_settings,
};

#[cfg(test)]
mod tests;
