#[path = "visitor.rs"]
pub(super) mod visitor;

use crate::imports::repository::graph::build_import_graph_arc;
use crate::reports::outcomes::Outcome;
use crate::reports::triage::DependencyEdge;
use rustc_hash::FxHashMap;

pub fn default_jobs() -> usize {
    std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get)
}

pub(super) fn import_edges(
    files: &[String],
    graph_files: Option<&[String]>,
    need_edges: bool,
) -> Option<Vec<DependencyEdge>> {
    if !need_edges {
        return None;
    }
    let graph = build_import_graph_arc(graph_files.unwrap_or(files));
    Some(
        graph
            .edges
            .iter()
            .map(|edge| DependencyEdge {
                source: edge.source.clone(),
                target: edge.target.clone(),
            })
            .collect(),
    )
}

pub(super) fn is_deterministic_parse_error(outcome: &Outcome) -> bool {
    matches!(outcome, Outcome::Unchecked(reason) if reason.starts_with("could not parse as "))
}

pub(super) fn has_transient_failure(outcomes: &FxHashMap<String, Outcome>) -> bool {
    outcomes
        .values()
        .any(|outcome| matches!(outcome, Outcome::Unchecked(_)) && !is_deterministic_parse_error(outcome))
}

#[cfg(test)]
#[path = "plan_tests.rs"]
mod tests;
