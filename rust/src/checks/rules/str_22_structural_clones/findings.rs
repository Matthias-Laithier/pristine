use rustc_hash::FxHashSet;

use crate::checks::core::clones_and_types::contract_features::isolated_feature;
use crate::checks::core::clones_and_types::structural::{StructuralBody, distinct_counterparts, format_witness};
use crate::checks::core::clones_and_types::{DEFAULT_ADVICE, ISOLATED_ADVICE};
use crate::contract::RepoContract;
use crate::reports::findings::{Finding, Severity};

use super::CHECK_ID;

pub(super) fn structural_finding(
    group: &[StructuralBody],
    checked: &FxHashSet<&str>,
    contract: Option<&RepoContract>,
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
    contract: Option<&RepoContract>,
) -> bool {
    let Some(origin) = isolated_feature(&reported.path, contract) else {
        return false;
    };
    counterparts
        .iter()
        .all(|other| isolated_feature(&other.path, contract).is_some_and(|feature| feature != origin))
}
