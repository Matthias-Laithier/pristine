use crate::checks::definitions::PathCheck;
use crate::reports::findings::Finding;
use crate::reports::outcomes::Outcome;

use super::inspect;
use super::workers::{self, PathRun};

pub(crate) fn run_path_fixture(files: &[String], check: &PathCheck) -> Vec<Finding> {
    let outcomes = files
        .iter()
        .map(|path| {
            let (outcome, _) = inspect::inspect_file_impl(path);
            assert!(!matches!(outcome, Outcome::Unchecked(_)), "{path}: {outcome:?}");
            (path.clone(), outcome)
        })
        .collect();
    let _session = workers::seed_graph(&outcomes, None);
    workers::run_live_path_checks(
        PathRun {
            checks: &[check],
            files,
            graph_files: None,
            outcomes: &outcomes,
        },
        1,
    )
}
