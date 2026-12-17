//! SAFE-6: injection-prone construction in Python and JS/TS.

pub mod python;
pub mod script;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile};

pub const CHECK_ID: &str = "SAFE-6";

fn check_injection(parsed: &ParsedFile) -> Vec<Finding> {
    match parsed.language {
        Language::Python => python::scan_python(parsed)
            .into_iter()
            .map(|(line, message)| Finding::code(parsed.path.clone(), line, CHECK_ID, Severity::Error, message))
            .collect(),
        language if language.is_script() => script::scan_script(parsed),
        _ => Vec::new(),
    }
}

pub const INJECTION: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Injection Patterns",
    summary: "Injection-prone construction: Python SQL built by formatting or concatenation, shell commands, eval, \
              pickle, and unsafe yaml.load; JS/TS/JSX/TSX non-literal markup, child_process exec of built strings, \
              Prisma raw unsafe queries, and eval.",
    languages: CheckLanguages::All,
    run: check_injection,
};

#[cfg(test)]
mod tests;
