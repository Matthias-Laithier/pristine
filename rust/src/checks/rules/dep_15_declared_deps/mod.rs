#[cfg(test)]
mod integration_tests;
mod python;
mod rust;
mod scripts;
#[cfg(test)]
mod tests;

use rustc_hash::FxHashMap;

use crate::checks::definitions::{Fact, FindingScope, PathCheck, PathCheckContext, SOURCE_LANGUAGES};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::imports::edges::cwd_realpath;
use crate::reports::findings::Finding;
use crate::reports::outcomes::Outcome;

pub(crate) use crate::syntax::rust_test_scope::has_rust_inline_tests;
pub(crate) use rust::extract_rust_dep_facts;

pub(super) const CHECK_ID: &str = "DEP-15";

pub const CHECK: PathCheck = PathCheck {
    languages: SOURCE_LANGUAGES,
    check_id: CHECK_ID,
    anchor: FindingScope::FileWithLine,
    facts: &[Fact::Imports],
    title: "Declared Package Dependencies",
    summary: concat!(
        "Production JS/TS, Python, and Rust files importing packages listed only as dev dependencies (error) or ",
        "missing from package.json, pyproject.toml, or the nearest Cargo.toml (warning). Skips stdlib, Node and Rust ",
        "builtin crates, local Rust items and glob-shadowed names, TYPE_CHECKING and ImportError-guarded optional ",
        "imports, URLs, tsconfig path aliases, configs, scripts, stories, tests, .d.ts, and test-only, example, ",
        "bench, or generated Rust code."
    ),
    run,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::path(
    "src/client_a.rs",
    &[
        ("src/lib.rs", "pub mod client_a;\n"),
        (
            "src/client_a.rs",
            "use serde::Deserialize;\n#[derive(Deserialize)]\npub struct Order { pub id: u64 }\n",
        ),
    ],
));

pub(crate) fn run(ctx: &PathCheckContext<'_>) -> Vec<Finding> {
    evaluate_with_outcomes(ctx.files, &cwd_realpath(), ctx.outcomes)
}

pub(crate) fn evaluate_with_outcomes(
    paths: &[String],
    current: &str,
    outcomes: &FxHashMap<String, Outcome>,
) -> Vec<Finding> {
    let mut findings = scripts::check_at_with_outcomes(paths, current, outcomes);
    findings.extend(rust::check_at_with_outcomes(paths, current, outcomes));
    findings.extend(python::check_at_with_outcomes(paths, current, outcomes));
    findings
        .sort_by(|left, right| (&left.path, left.line, &left.message).cmp(&(&right.path, right.line, &right.message)));
    findings
}

#[cfg(test)]
pub(crate) fn evaluate(paths: &[String], current: &str) -> Vec<Finding> {
    evaluate_with_outcomes(paths, current, &FxHashMap::default())
}

#[cfg(test)]
pub(crate) use evaluate as run_at;
#[cfg(test)]
pub(crate) use evaluate_with_outcomes as run_at_with_outcomes;
