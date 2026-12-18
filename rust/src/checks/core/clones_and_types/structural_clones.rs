use rustc_hash::FxHashSet;

use crate::checks::definitions::{PathCheck, PathCheckContext};
use crate::reports::findings::{Finding, Severity};

use super::contract_features::{contract_for, isolated_feature};
use super::function_clones::is_compared_rust;
use super::io;
use super::io::{is_compared_python, is_compared_script};
use super::python::structural;
use super::script::structural as script_structural;
use super::structural::{StructuralBody, distinct_counterparts, format_witness};
use super::{DEFAULT_ADVICE, ISOLATED_ADVICE};

pub const CHECK_ID: &str = "STR-22";
pub const SUMMARY: &str = concat!(
    "Python and JS/TS/JSX/TSX functions, methods, and block-bodied arrows of at least 6 statements with control ",
    "flow (or 8+ flat statements) whose logic is identical after alpha-normalizing local variable and parameter ",
    "names while keeping free names, callees, attributes, object/destructuring keys, operators, literals, and ",
    "explicit types intact. Exact clones already covered by STR-10 are not double-reported; test, generated, ",
    "vendored, migration, and template files, overloads, abstract methods, and protocol stubs are exempt."
);

pub const CHECK: PathCheck = PathCheck {
    check_id: CHECK_ID,
    title: "Structural Function Clones",
    summary: SUMMARY,
    run: run_structural_clones,
};

fn run_structural_clones(context: &PathCheckContext<'_>) -> Vec<Finding> {
    let paths = context.files;
    let has_python = paths.iter().any(|path| is_compared_python(path));
    let has_scripts = paths.iter().any(|path| is_compared_script(path));
    let has_rust = paths.iter().any(|path| is_compared_rust(path));
    if !(has_python || has_scripts || has_rust) {
        return Vec::new();
    }
    let checked: FxHashSet<&str> = paths.iter().map(String::as_str).collect();
    let expanded = io::expand_clone_files(paths, context.outcomes);
    let (groups, failures) = collect_groups(
        &expanded,
        context.outcomes,
        Scope::new(has_python, has_scripts, has_rust),
    );
    let contract = if groups.is_empty() { None } else { contract_for(paths) };
    let mut findings: Vec<Finding> = groups
        .iter()
        .filter_map(|group| structural_finding(group, &checked, contract.as_ref()))
        .collect();
    findings.extend(failures);
    findings
}

struct Scope {
    bodies: bool,
    scripts: bool,
}

impl Scope {
    const fn new(has_python: bool, has_scripts: bool, has_rust: bool) -> Self {
        Self {
            bodies: has_python || has_rust,
            scripts: has_scripts,
        }
    }
}

fn collect_groups(
    expanded: &[String],
    outcomes: &rustc_hash::FxHashMap<String, crate::reports::outcomes::Outcome>,
    scope: Scope,
) -> (Vec<Vec<StructuralBody>>, Vec<Finding>) {
    let (bodies, scripts) = split_paths(expanded);
    let structural_groups = if scope.bodies {
        structural::structural_groups(&bodies, outcomes)
    } else {
        Vec::new()
    };
    let (script_groups, failures) = if scope.scripts {
        script_structural::script_structural_groups(&scripts, outcomes)
    } else {
        (Vec::new(), Vec::new())
    };
    (structural_groups.into_iter().chain(script_groups).collect(), failures)
}

fn split_paths(expanded: &[String]) -> (Vec<&str>, Vec<&str>) {
    let mut bodies = Vec::new();
    let mut scripts = Vec::new();
    for path in expanded {
        if is_compared_python(path) || is_compared_rust(path) {
            bodies.push(path.as_str());
        } else if is_compared_script(path) {
            scripts.push(path.as_str());
        }
    }
    (bodies, scripts)
}

fn structural_finding(
    group: &[StructuralBody],
    checked: &FxHashSet<&str>,
    contract: Option<&crate::contract::RepoContract>,
) -> Option<Finding> {
    let reported = group.iter().find(|body| checked.contains(body.path.as_str()))?;
    let counterparts = distinct_counterparts(reported, group);
    if counterparts.is_empty() {
        return None;
    }
    let others = counterpart_list(reported, &counterparts);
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
        format!("function {} duplicates the logic of {others}; {advice}", reported.name),
    ))
}

fn counterpart_list(reported: &StructuralBody, counterparts: &[&StructuralBody]) -> String {
    counterparts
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
        .join(", ")
}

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
