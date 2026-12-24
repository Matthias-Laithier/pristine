use crate::reports::findings::Finding;

use super::super::entries::{CacheEntry, CacheKey, CheckedFacts, LightOutcome};
use super::super::stats::is_valid_key;
use super::findings::{CompactFinding, expand_finding};
use super::format::{CompactEntry, CompactLight};
use super::strings::StringArena;

pub(super) type ExpandedEntry = (CacheEntry, Option<CheckedFacts>);
pub(super) type OwnedEntry = CompactEntry<String, CompactLight<Box<CheckedFacts>>>;
pub(super) type OwnedLightEntry = CompactEntry<String, CompactLight<()>>;

pub(super) fn expand_valid_light_entry(entry: OwnedLightEntry, strings: &StringArena) -> Option<CacheEntry> {
    expand_valid_compact(entry, strings).map(|(expanded, _)| expanded)
}

pub(super) fn expand_valid_entry(entry: OwnedEntry, strings: &StringArena) -> Option<ExpandedEntry> {
    let (expanded, facts) = expand_valid_compact(entry, strings)?;
    Some((expanded, facts.map(|boxed| *boxed)))
}

fn expand_valid_compact<F>(
    entry: CompactEntry<String, CompactLight<F>>,
    strings: &StringArena,
) -> Option<(CacheEntry, Option<F>)> {
    if !is_valid_key(&entry.path) {
        return None;
    }
    let (light, facts) = expand_light(entry.light, &entry.path, strings)?;
    let key = CacheKey {
        path: entry.path,
        contract_hash: entry.contract_hash,
        signature: entry.signature,
        content_hash: entry.content_hash,
    };
    Some((
        CacheEntry {
            key,
            light,
            recorded_ns: entry.recorded_ns,
        },
        facts,
    ))
}

fn expand_light<F>(light: CompactLight<F>, path: &str, strings: &StringArena) -> Option<(LightOutcome, Option<F>)> {
    Some(match light {
        CompactLight::Checked(findings, facts) => {
            let expanded = expand_findings(findings, path, strings)?;
            (LightOutcome::Checked(expanded), Some(facts))
        }
        CompactLight::Unsupported(position) => (LightOutcome::Unsupported(strings.value(position)?.to_string()), None),
        CompactLight::Skipped(position) => (LightOutcome::Skipped(strings.value(position)?.to_string()), None),
    })
}

fn expand_findings(findings: Vec<CompactFinding>, path: &str, strings: &StringArena) -> Option<Vec<Finding>> {
    let mut expanded = Vec::with_capacity(findings.len());
    for finding in findings {
        expanded.push(expand_finding(finding, path, strings)?);
    }
    Some(expanded)
}
