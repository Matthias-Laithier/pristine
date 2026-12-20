mod findings;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::checks::core::clones_and_types::contract_features::contract_for;
use crate::checks::core::clones_and_types::io::{self, is_compared_python, is_compared_rust, is_compared_script};
use crate::checks::core::clones_and_types::python::structural;
use crate::checks::core::clones_and_types::script::structural as script_structural;
use crate::checks::core::clones_and_types::structural::StructuralBody;
use crate::checks::definitions::{Fact, FindingScope, PathCheck, PathCheckContext, SOURCE_LANGUAGES};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::Finding;
use crate::reports::outcomes::Outcome;

use findings::structural_finding;

pub const CHECK_ID: &str = "STR-22";
pub const SUMMARY: &str = concat!(
    "Functions, methods and block-bodied arrows with at least 6 statements and control flow (Rust counts top-level ",
    "statements), or 8+ flat statements, whose logic is identical after normalizing local and parameter ",
    "names while keeping free names, callees, attributes, object/destructuring keys, operators, literals, and ",
    "explicit types intact. Exact clones already covered by STR-10 are not double-reported; test, generated, ",
    "vendored, migration, and template files, overloads, abstract methods, and protocol stubs are exempt."
);

pub const CHECK: PathCheck = PathCheck {
    languages: SOURCE_LANGUAGES,
    check_id: CHECK_ID,
    anchor: FindingScope::Line,
    facts: &[Fact::Structural],
    title: "Structural Function Clones",
    summary: SUMMARY,
    run: run_structural_clones,
};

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
const RUST_RENAMED_SOURCE: &str = concat!(
    "pub fn settle_order(enabled: bool, amount: i32) -> i32 {\n",
    "    let mut subtotal = 0;\n",
    "    if enabled {\n",
    "        subtotal += amount;\n",
    "    }\n",
    "    let charge = subtotal + 5;\n",
    "    let levy = charge * 2;\n",
    "    let final_val = levy - 1;\n",
    "    let bounded = final_val + amount;\n",
    "    bounded\n",
    "}\n",
);

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::path(
    "src/billing/exact.rs",
    &[
        ("src/lib.rs", "pub mod billing;\n"),
        ("src/billing/mod.rs", "pub mod exact;\npub mod order;\n"),
        ("src/billing/exact.rs", RUST_EXACT_SOURCE),
        ("src/billing/order.rs", RUST_RENAMED_SOURCE),
    ],
));

fn run_structural_clones(context: &PathCheckContext<'_>) -> Vec<Finding> {
    let paths = context.files;
    let has_python = paths.iter().any(|path| is_compared_python(path));
    let has_scripts = paths.iter().any(|path| is_compared_script(path));
    let has_rust = paths.iter().any(|path| is_compared_rust(path));
    if !(has_python || has_scripts || has_rust) {
        return Vec::new();
    }
    let checked: FxHashSet<&str> = paths.iter().map(String::as_str).collect();
    let expanded = io::expand_clone_files(paths);
    let scope = Scope {
        bodies: has_python || has_rust,
        scripts: has_scripts,
    };
    let (groups, failures) = collect_groups(&expanded, context.outcomes, scope);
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

fn collect_groups(
    expanded: &[String],
    outcomes: &FxHashMap<String, Outcome>,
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

#[cfg(test)]
mod rust_tests;
#[cfg(test)]
mod tests;
