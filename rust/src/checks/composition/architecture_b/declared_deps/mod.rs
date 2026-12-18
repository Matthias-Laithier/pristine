mod python;
mod rust;
mod scripts;

use rustc_hash::FxHashMap;

use crate::checks::definitions::{PathCheck, PathCheckContext};
use crate::imports::edges::cwd_realpath;
use crate::reports::findings::Finding;
use crate::reports::outcomes::Outcome;

pub(super) const CHECK_ID: &str = "DEP-15";

pub const CHECK: PathCheck = PathCheck {
    check_id: CHECK_ID,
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

fn run(ctx: &PathCheckContext<'_>) -> Vec<Finding> {
    evaluate_with_outcomes(ctx.files, &cwd_realpath(), ctx.outcomes)
}

pub(super) fn evaluate_with_outcomes(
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
pub(super) fn evaluate(paths: &[String], current: &str) -> Vec<Finding> {
    evaluate_with_outcomes(paths, current, &FxHashMap::default())
}

#[cfg(test)]
pub(super) use evaluate as run_at;
#[cfg(test)]
pub(super) use evaluate_with_outcomes as run_at_with_outcomes;
