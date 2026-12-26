#[path = "visitor.rs"]
pub(super) mod visitor;

use crate::catalog::check_listing::matches_selector;
use crate::checks::definitions::{Fact, FileCheck, PathCheck};
use crate::checks::registry::{direct_file_checks_for, file_visitors_for, path_checks};
use crate::imports::repository::graph::build_import_graph_arc;
use crate::reports::outcomes::Outcome;
use crate::reports::triage::DependencyEdge;
use crate::syntax::Language;
use rustc_hash::FxHashMap;

use self::visitor::VisitorPlan;

#[derive(Clone, Copy)]
pub(super) struct FactNeeds(u64);

impl FactNeeds {
    pub(super) fn all() -> Self {
        Self(u64::MAX)
    }

    pub(super) fn contains(self, fact: Fact) -> bool {
        self.0 & fact as u64 != 0
    }

    pub(super) fn for_selectors(only: &[String], need_edges: bool) -> Self {
        if only.is_empty() {
            return Self::all();
        }
        let selected = path_checks().iter().filter(|check| is_selected(check.check_id, only));
        Self::from_facts(selected.flat_map(|check| check.facts), need_edges)
    }

    pub(super) fn from_facts(facts: impl IntoIterator<Item = &'static Fact>, need_edges: bool) -> Self {
        let mut needs = Self(0);
        for &fact in facts {
            needs.0 |= fact as u64;
        }
        if need_edges || needs.contains(Fact::Graph) {
            needs.0 |= Fact::Imports as u64;
        }
        needs
    }
}

struct SelectedLanguagePlan {
    direct: Vec<&'static FileCheck>,
    visitors: VisitorPlan,
}

pub(super) struct PlanRef<'a> {
    pub(super) direct: &'a [&'static FileCheck],
    pub(super) visitors: &'a VisitorPlan,
}

#[derive(Default)]
pub(super) struct FilePlan {
    only: Vec<String>,
    facts: Option<(bool, FactNeeds)>,
    selected: FxHashMap<Language, SelectedLanguagePlan>,
}

impl FilePlan {
    pub(super) fn select(&mut self, only: Vec<String>, edges: bool) -> FactNeeds {
        if only != self.only {
            self.only = only;
            self.selected.clear();
            self.facts = None;
        }
        if let Some((previous, needs)) = self.facts
            && previous == edges
        {
            return needs;
        }
        let needs = FactNeeds::for_selectors(&self.only, edges);
        self.facts = Some((edges, needs));
        needs
    }

    pub(super) fn plan(&mut self, language: Language) -> PlanRef<'_> {
        if self.only.is_empty() {
            return PlanRef {
                direct: direct_file_checks_for(language),
                visitors: VisitorPlan::for_all(language),
            };
        }
        let only = &self.only;
        let entry = self
            .selected
            .entry(language)
            .or_insert_with(|| SelectedLanguagePlan::new(language, only));
        PlanRef {
            direct: &entry.direct,
            visitors: &entry.visitors,
        }
    }
}

impl SelectedLanguagePlan {
    fn new(language: Language, only: &[String]) -> Self {
        let direct = direct_file_checks_for(language)
            .iter()
            .copied()
            .filter(|check| is_selected(check.check_id, only))
            .collect();
        let visitors = file_visitors_for(language)
            .iter()
            .copied()
            .filter(|check| is_selected(check.check_id, only))
            .collect();
        Self {
            direct,
            visitors: VisitorPlan::build(language, visitors),
        }
    }
}

pub fn default_jobs() -> usize {
    std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get)
}

pub(super) fn is_selected(check_id: &str, only: &[String]) -> bool {
    only.is_empty() || only.iter().any(|selector| matches_selector(check_id, selector))
}

pub(super) fn selected_path_checks(only: &[String]) -> Vec<&'static PathCheck> {
    path_checks()
        .iter()
        .copied()
        .filter(|check| is_selected(check.check_id, only))
        .collect()
}

pub fn needs_repository_graph(only: &[String]) -> bool {
    path_checks()
        .iter()
        .any(|check| check.facts.contains(&Fact::Graph) && is_selected(check.check_id, only))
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
