//! STR-10: identical function bodies.

use rustc_hash::FxHashSet;

use crate::checks::definitions::{PathCheck, PathCheckContext};
use crate::reports::findings::{Finding, Severity};

use super::compared::{PYTHON_SUFFIX, compared, is_compared_python, is_compared_script};
use super::io;
use super::python_clone;
use super::script_clone;

pub const CHECK_ID: &str = "STR-10";
pub const EXTRACTION_ADVICE: &str = "extract the shared behavior into one function or method that every caller uses";
pub const SUMMARY: &str = "Python functions and methods whose bodies of at least 6 statements are identical after parsing, identifiers included, across the repository. Test, generated, vendored, migration, and template files, overloads, abstract methods, and protocol stubs are exempt. Each group is reported once, on its first checked member. JS/TS functions, methods, and block-bodied arrows use exact syntax trees, including identifiers and literal spelling, with comments and optional semicolons ignored, at the same threshold.";

fn run_function_clones(context: &PathCheckContext<'_>) -> Vec<Finding> {
    let paths = context.files;
    let has_python = paths.iter().any(|path| is_compared_python(path));
    let has_scripts = paths.iter().any(|path| is_compared_script(path));
    if !(has_python || has_scripts) {
        return Vec::new();
    }
    let checked: FxHashSet<String> = paths.iter().cloned().collect();
    let expanded = io::expand_compared_files(paths);
    let mut python = Vec::new();
    let mut scripts = Vec::new();
    for path in expanded.iter() {
        if !compared(path) {
            continue;
        }
        if path.ends_with(PYTHON_SUFFIX) {
            python.push(path.clone());
        } else {
            scripts.push(path.clone());
        }
    }
    let python_groups = if has_python {
        python_clone::clone_groups(&python, context.outcomes)
    } else {
        Vec::new()
    };
    let (script_groups, failures) = if has_scripts {
        script_clone::script_groups(&scripts, context.outcomes)
    } else {
        (Vec::new(), Vec::new())
    };
    let mut findings = Vec::new();
    for group in &python_groups {
        let Some(reported) = python_clone::is_reported(group, &checked) else {
            continue;
        };
        let others = python_clone::other_members(group, reported);
        findings.push(Finding::code(
            reported.path.clone(),
            reported.line,
            CHECK_ID,
            Severity::Warning,
            format!(
                "function {} has the same body as {}; {EXTRACTION_ADVICE}",
                reported.name, others
            ),
        ));
    }
    for group in &script_groups {
        let Some(reported) = script_clone::is_reported(group, &checked) else {
            continue;
        };
        let others = script_clone::other_members(group, reported);
        findings.push(Finding::code(
            reported.path.clone(),
            reported.line,
            CHECK_ID,
            Severity::Warning,
            format!(
                "function {} has the same body as {}; {EXTRACTION_ADVICE}",
                reported.name, others
            ),
        ));
    }
    findings.extend(failures);
    findings
}

pub const CHECK: PathCheck = PathCheck {
    check_id: CHECK_ID,
    title: "Identical Function Bodies",
    summary: SUMMARY,
    run: run_function_clones,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_and_advice_match_the_python_wording() {
        assert!(SUMMARY.starts_with("Python functions and methods whose bodies of at least 6 statements"));
        assert!(SUMMARY.ends_with("at the same threshold."));
        assert_eq!(
            EXTRACTION_ADVICE,
            "extract the shared behavior into one function or method that every caller uses"
        );
    }
}
