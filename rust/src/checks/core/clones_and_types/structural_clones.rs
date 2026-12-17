//! STR-22: structural function clones.

use rustc_hash::FxHashSet;

use crate::checks::definitions::{PathCheck, PathCheckContext};
use crate::reports::findings::{Finding, Severity};

use super::compared::{PYTHON_SUFFIX, is_compared_python, is_compared_script};
use super::contract_features::{contract_for, isolated_feature};
use super::io;
use super::python_structural;
use super::script_structural;
use super::structural::{StructuralBody, distinct_counterparts, format_witness};

pub const CHECK_ID: &str = "STR-22";
pub const DEFAULT_ADVICE: &str =
    "parameterize and extract the shared logic into one function or method that every caller uses";
pub const ISOLATED_ADVICE: &str =
    "extract the shared logic into a lower shared module if these isolated features share the same domain";
pub const SUMMARY: &str = "Python and JS/TS/JSX/TSX functions, methods, and block-bodied arrows of at least 6 statements with control flow (or 8+ flat statements) whose logic is identical after alpha-normalizing local variable and parameter names while keeping free names, callees, attributes, object/destructuring keys, operators, literals, and explicit types intact. Exact clones already covered by STR-10 are not double-reported; test, generated, vendored, migration, and template files, overloads, abstract methods, and protocol stubs are exempt.";

fn spans_isolated_features(
    reported: &StructuralBody,
    counterparts: &[&StructuralBody],
    contract: Option<&crate::contract::RepoContract>,
) -> bool {
    let Some(origin) = isolated_feature(&reported.path, contract) else {
        return false;
    };
    counterparts
        .iter()
        .all(|other| isolated_feature(&other.path, contract).is_some_and(|feature| feature != origin))
}

fn structural_finding(
    group: &[StructuralBody],
    checked: &FxHashSet<String>,
    contract: Option<&crate::contract::RepoContract>,
) -> Option<Finding> {
    let reported = group.iter().find(|body| checked.contains(&body.path))?;
    let counterparts = distinct_counterparts(reported, group);
    if counterparts.is_empty() {
        return None;
    }
    let others = counterparts
        .iter()
        .map(|other| {
            format!(
                "{} at {}:{}{}",
                other.name,
                other.path,
                other.line,
                format_witness(&reported.bindings, &other.bindings)
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    let advice = if spans_isolated_features(reported, &counterparts, contract) {
        ISOLATED_ADVICE
    } else {
        DEFAULT_ADVICE
    };
    Some(Finding::code(
        reported.path.clone(),
        reported.line,
        CHECK_ID,
        Severity::Warning,
        format!(
            "function {} duplicates the logic of {}; {advice}",
            reported.name, others
        ),
    ))
}

fn run_structural_clones(context: &PathCheckContext<'_>) -> Vec<Finding> {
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
        if is_compared_python(path) {
            python.push(path.clone());
        } else if !path.ends_with(PYTHON_SUFFIX) && is_compared_script(path) {
            scripts.push(path.clone());
        }
    }
    let python_groups = if has_python {
        python_structural::structural_groups(&python, context.outcomes)
    } else {
        Vec::new()
    };
    let (script_groups, failures) = if has_scripts {
        script_structural::script_structural_groups(&scripts, context.outcomes)
    } else {
        (Vec::new(), Vec::new())
    };
    let has_groups = !(python_groups.is_empty() && script_groups.is_empty());
    let contract = if has_groups { contract_for(paths) } else { None };
    let mut findings = Vec::new();
    for group in python_groups.iter().chain(script_groups.iter()) {
        if let Some(finding) = structural_finding(group, &checked, contract.as_ref()) {
            findings.push(finding);
        }
    }
    findings.extend(failures);
    findings
}

pub const CHECK: PathCheck = PathCheck {
    check_id: CHECK_ID,
    title: "Structural Function Clones",
    summary: SUMMARY,
    run: run_structural_clones,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advice_and_summary_match_the_python_wording() {
        assert_eq!(
            DEFAULT_ADVICE,
            "parameterize and extract the shared logic into one function or method that every caller uses"
        );
        assert_eq!(
            ISOLATED_ADVICE,
            "extract the shared logic into a lower shared module if these isolated features share the same domain"
        );
        assert!(SUMMARY.contains("at least 6 statements with control flow (or 8+ flat statements)"));
        assert!(SUMMARY.ends_with("protocol stubs are exempt."));
    }

    #[test]
    fn findings_are_reported_on_the_first_checked_member_only() {
        let group = vec![
            StructuralBody {
                path: "a.py".to_string(),
                line: 1,
                name: "first".to_string(),
                structural_hash: "same".to_string(),
                exact_hash: "one".to_string(),
                bindings: vec!["total".to_string()],
            },
            StructuralBody {
                path: "b.py".to_string(),
                line: 4,
                name: "second".to_string(),
                structural_hash: "same".to_string(),
                exact_hash: "two".to_string(),
                bindings: vec!["subtotal".to_string()],
            },
        ];
        let checked: FxHashSet<String> = ["b.py".to_string()].into_iter().collect();
        let finding = structural_finding(&group, &checked, None).expect("finding");
        assert_eq!(finding.path, "b.py");
        assert_eq!(finding.line, 4);
        assert!(finding.message.contains("first at a.py:1 (renamed: subtotal->total)"));
        assert!(finding.message.ends_with(DEFAULT_ADVICE));
    }
}
