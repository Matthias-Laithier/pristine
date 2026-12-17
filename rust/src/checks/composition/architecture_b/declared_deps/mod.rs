mod python;
mod scripts;

use rustc_hash::FxHashMap;

use crate::checks::definitions::{PathCheck, PathCheckContext};
use crate::imports::edges::cwd_realpath;
use crate::reports::findings::Finding;
use crate::reports::outcomes::Outcome;

pub const CHECK_ID: &str = "DEP-15";

#[cfg(test)]
pub(super) fn run_at(paths: &[String], current: &str) -> Vec<Finding> {
    evaluate(paths, None, current)
}

#[cfg(test)]
pub(super) fn run_at_with_outcomes(
    paths: &[String],
    current: &str,
    outcomes: &FxHashMap<String, Outcome>,
) -> Vec<Finding> {
    evaluate(paths, Some(outcomes), current)
}

fn run(ctx: &PathCheckContext<'_>) -> Vec<Finding> {
    evaluate(ctx.files, Some(ctx.outcomes), &cwd_realpath())
}

/// `outcomes` carries the import facts extracted by the engine for this run.
/// Files whose cached facts cannot produce a finding are skipped without
/// touching the filesystem; the rest are read and parsed in parallel.
fn evaluate(paths: &[String], outcomes: Option<&FxHashMap<String, Outcome>>, current: &str) -> Vec<Finding> {
    let mut findings = scripts::check_at(paths, current, outcomes);
    findings.extend(python::check_at(paths, current, outcomes));
    findings
        .sort_by(|left, right| (&left.path, left.line, &left.message).cmp(&(&right.path, right.line, &right.message)));
    findings
}

pub const CHECK: PathCheck = PathCheck {
    check_id: CHECK_ID,
    title: "Declared Package Dependencies",
    summary: "Production JS/TS and Python files importing packages listed only as dev dependencies (error) or missing from package.json / pyproject.toml altogether (warning). Skips stdlib/Node builtins, local modules, TYPE_CHECKING and ImportError-guarded optional imports, URLs, tsconfig path aliases, configs, scripts, stories, tests, and .d.ts.",
    run,
};
