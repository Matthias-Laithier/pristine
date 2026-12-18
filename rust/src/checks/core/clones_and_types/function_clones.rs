use rustc_hash::FxHashSet;

use crate::checks::definitions::{PathCheck, PathCheckContext};
use crate::imports::repository::files::path_suffix;
use crate::reports::findings::{Finding, Severity};

use super::EXTRACTION_ADVICE;
use super::io::{self, RUST_SUFFIX};
use super::io::{compared, is_compared_python, is_compared_script};
use super::python::clone;
use super::rust;
use super::script::clone as script_clone;
use super::structural::{FunctionBody, is_reported, other_members};

pub const CHECK_ID: &str = "STR-10";
pub const SUMMARY: &str = concat!(
    "Python functions and methods whose bodies of at least 6 statements are identical after parsing, identifiers ",
    "included, across the repository. Test, generated, vendored, migration, and template files, overloads, abstract ",
    "methods, and protocol stubs are exempt. Each group is reported once, on its first checked member. JS/TS ",
    "functions, methods, and block-bodied arrows use exact syntax trees, including identifiers and literal spelling, ",
    "with comments and optional semicolons ignored, at the same threshold."
);

pub const CHECK: PathCheck = PathCheck {
    check_id: CHECK_ID,
    title: "Identical Function Bodies",
    summary: SUMMARY,
    run: run_function_clones,
};

pub fn is_compared_rust(path: &str) -> bool {
    path_suffix(path) == RUST_SUFFIX && compared(path)
}

fn run_function_clones(context: &PathCheckContext<'_>) -> Vec<Finding> {
    let paths = context.files;
    let scope = Scope::of(paths);
    if scope.is_empty() {
        return Vec::new();
    }
    let checked: FxHashSet<&str> = paths.iter().map(String::as_str).collect();
    let expanded = io::expand_clone_files(paths, context.outcomes);
    let selected = Selected::from(&expanded);
    let mut findings = body_findings(&selected, &scope, context.outcomes, &checked);
    if scope.scripts {
        let (groups, failures) = script_clone::script_groups(&selected.scripts, context.outcomes);
        findings.extend(group_findings(&groups, &checked));
        findings.extend(failures);
    }
    findings
}

struct Scope {
    python: bool,
    scripts: bool,
    rust: bool,
}

impl Scope {
    fn of(paths: &[String]) -> Self {
        Self {
            python: paths.iter().any(|path| is_compared_python(path)),
            scripts: paths.iter().any(|path| is_compared_script(path)),
            rust: paths.iter().any(|path| is_compared_rust(path)),
        }
    }

    fn is_empty(&self) -> bool {
        !(self.python || self.scripts || self.rust)
    }
}

fn body_findings(
    selected: &Selected<'_>,
    scope: &Scope,
    outcomes: &rustc_hash::FxHashMap<String, crate::reports::outcomes::Outcome>,
    checked: &FxHashSet<&str>,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    if scope.python {
        findings.extend(group_findings(
            &clone::clone_groups(&selected.python, outcomes),
            checked,
        ));
    }
    if scope.rust {
        findings.extend(group_findings(&rust::clone_groups(&selected.rust, outcomes), checked));
    }
    findings
}

struct Selected<'a> {
    python: Vec<&'a str>,
    rust: Vec<&'a str>,
    scripts: Vec<&'a str>,
}

impl<'a> Selected<'a> {
    fn from(expanded: &'a [String]) -> Self {
        let mut selected = Self {
            python: Vec::new(),
            rust: Vec::new(),
            scripts: Vec::new(),
        };
        for path in expanded {
            if !compared(path) {
                continue;
            }
            if is_compared_python(path) {
                selected.python.push(path);
            } else if is_compared_rust(path) {
                selected.rust.push(path);
            } else {
                selected.scripts.push(path);
            }
        }
        selected
    }
}

fn group_findings(groups: &[Vec<FunctionBody>], checked: &FxHashSet<&str>) -> Vec<Finding> {
    groups
        .iter()
        .filter_map(|group| clone_finding(group, checked))
        .collect()
}

fn clone_finding(group: &[FunctionBody], checked: &FxHashSet<&str>) -> Option<Finding> {
    let reported = is_reported(group, checked)?;
    let others = other_members(group, reported);
    Some(Finding::code(
        reported.path.clone(),
        reported.line,
        CHECK_ID,
        Severity::Warning,
        format!(
            "function {} has the same body as {others}; {EXTRACTION_ADVICE}",
            reported.name
        ),
    ))
}
