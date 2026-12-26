use crate::checks::definitions::PathCheck;
use crate::reports::findings::Finding;
use crate::reports::outcomes::Outcome;

use super::workers::{self, PathRun};
use super::{inspect, plan};

pub(crate) fn run_path_fixture(files: &[String], check: &PathCheck) -> Vec<Finding> {
    let mut plan = plan::FilePlan::default();
    plan.select(vec![check.check_id.to_string()], false);
    let needs = plan::FactNeeds::from_facts(check.facts, false);
    let outcomes = files
        .iter()
        .map(|path| {
            let (outcome, _) = inspect::inspect_file_impl(path, &mut plan, needs);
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
