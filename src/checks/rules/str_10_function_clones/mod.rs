use rustc_hash::{FxHashMap, FxHashSet};

use crate::checks::core::clones_and_types::EXTRACTION_ADVICE;
use crate::checks::core::clones_and_types::io::{
    self, compared, is_compared_python, is_compared_rust, is_compared_script,
};
use crate::checks::core::clones_and_types::python::clone;
use crate::checks::core::clones_and_types::rust;
use crate::checks::core::clones_and_types::script::clone as script_clone;
use crate::checks::core::clones_and_types::structural::{FunctionBody, is_reported, other_members};
use crate::checks::definitions::{Fact, FindingScope, PathCheck, PathCheckContext, SOURCE_LANGUAGES};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::reports::outcomes::Outcome;

pub const CHECK_ID: &str = "STR-10";
pub const SUMMARY: &str = concat!(
    "Python and Rust functions and methods whose bodies of at least 6 statements are identical after parsing, identifiers ",
    "included, across the repository. Test, generated, vendored, migration, and template files, overloads, abstract ",
    "methods, and protocol stubs are exempt. Each group is reported once, on its first checked member. JS/TS ",
    "functions, methods, and block-bodied arrows use exact syntax trees, including identifiers and literal spelling, ",
    "with comments and optional semicolons ignored, at the same threshold."
);

pub const CHECK: PathCheck = PathCheck {
    languages: SOURCE_LANGUAGES,
    check_id: CHECK_ID,
    anchor: FindingScope::Line,
    facts: &[Fact::Clones],
    title: "Identical Function Bodies",
    summary: SUMMARY,
    run: run_function_clones,
};

#[cfg(test)]
const RUST_INVOICE_SOURCE: &str = concat!(
    "pub fn settle_invoice(active: bool, base: i32) -> i32 {\n",
    "    let mut total = 0;\n",
    "    if active {\n",
    "        total += base;\n",
    "    }\n",
    "    let fee = total + 5;\n",
    "    let tax = fee * 2;\n",
    "    let net = tax - 1;\n",
    "    let capped = net + base;\n",
    "    capped\n",
    "}\n",
);

#[cfg(test)]
const RUST_EXACT_SOURCE: &str = concat!(
    "pub fn settle_copy(active: bool, base: i32) -> i32 {\n",
    "    let mut total = 0;\n",
    "    if active {\n",
    "        total += base;\n",
    "    }\n",
    "    let fee = total + 5;\n",
    "    let tax = fee * 2;\n",
    "    let net = tax - 1;\n",
    "    let capped = net + base;\n",
    "    capped\n",
    "}\n",
);

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::path(
    "src/billing/exact.rs",
    &[
        ("src/lib.rs", "pub mod billing;\n"),
        ("src/billing/mod.rs", "pub mod exact;\npub mod invoice;\n"),
        ("src/billing/invoice.rs", RUST_INVOICE_SOURCE),
        ("src/billing/exact.rs", RUST_EXACT_SOURCE),
    ],
));

fn run_function_clones(context: &PathCheckContext<'_>) -> Vec<Finding> {
    let paths = context.files;
    let scope = Scope::of(paths);
    if scope.is_empty() {
        return Vec::new();
    }
    let checked: FxHashSet<&str> = paths.iter().map(String::as_str).collect();
    let expanded = io::expand_clone_files(paths);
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
    outcomes: &FxHashMap<String, Outcome>,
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

#[cfg(test)]
mod script_tests;
#[cfg(test)]
mod tests;
