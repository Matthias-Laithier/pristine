use super::file_facts::{Facts, Outcomes, Sources, is_eligible, is_skipped, nfkc_ascii, outcome_facts};
use super::python_calls::parse_worker_facts;
use crate::imports::edges::SourceFile;
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
const FACTORY_ROOTS: &[&str] = string_list![
    "aiohttp" =>, "anthropic" =>, "asyncpg" =>, "boto3" =>, "httpx" =>, "mistralai" =>, "motor" =>, "openai" =>, "psycopg_pool" =>, "pymongo" =>, "qdrant_client" =>, "redis" =>, "requests" =>, "sqlalchemy" =>,
];
pub type KnownSettings = FxHashSet<(String, String)>;
type SettingEdge = (String, char, String, String);
type Eligible<'a> = (String, &'a SourceFile, Option<Facts>);
pub fn settings_rows(facts: &FxHashMap<String, Facts>) -> Vec<(String, (String, usize))> {
    facts
        .iter()
        .flat_map(|(path, rows)| {
            rows.iter()
                .filter(|row| row.1 == 0 && !row.0.contains('\n'))
                .map(|row| (path.clone(), row.clone()))
        })
        .collect()
}
fn setting_edge(path: &str, key: &str) -> Option<SettingEdge> {
    let kind = key.chars().next()?;
    if key.len() < 3 || key.as_bytes()[1] != b':' {
        return None;
    }
    let (name, base) = key[2..].split_once(':')?;
    Some((path.to_string(), kind, name.to_string(), base.to_string()))
}
fn edge_matches(path: &str, kind: char, base: &str, known: &KnownSettings, names: &FxHashSet<String>) -> bool {
    (kind == 'L' && known.contains(&(path.to_string(), base.to_string()))) || (kind != 'L' && names.contains(base))
}
pub fn settings(rows: &[(String, (String, usize))]) -> (FxHashSet<String>, KnownSettings) {
    let mut known = KnownSettings::default();
    let mut edges = Vec::new();
    for (path, (key, _)) in rows {
        if let Some(name) = key.strip_prefix("D:") {
            known.insert((path.clone(), name.to_string()));
            continue;
        }
        if let Some(edge) = setting_edge(path, key) {
            edges.push(edge);
        }
    }
    loop {
        let names: FxHashSet<String> = known.iter().map(|(_, name)| name.clone()).collect();
        let added: KnownSettings = edges
            .iter()
            .filter(|(path, kind, _, base)| edge_matches(path, *kind, base, &known, &names))
            .map(|(path, _, name, _)| (path.clone(), name.clone()))
            .collect();
        if added.is_subset(&known) {
            return (names, known);
        }
        known.extend(added);
    }
}
fn may_define_settings(text: &str, settings: &FxHashSet<String>) -> bool {
    if !text.contains("class ") || !text.contains('(') {
        return false;
    }
    let normalized = nfkc_ascii(text);
    normalized.contains("BaseSettings") || settings.iter().any(|name| normalized.contains(name.as_str()))
}
fn may_call(text: &str, settings: &FxHashSet<String>) -> bool {
    if !text.contains('(') {
        return false;
    }
    let normalized = nfkc_ascii(text);
    FACTORY_ROOTS.iter().any(|root| normalized.contains(*root))
        || settings.iter().any(|name| normalized.contains(name.as_str()))
}
fn scan_candidates(
    candidates: &[(String, &SourceFile)],
    facts: &mut FxHashMap<String, Facts>,
    parsed: &mut FxHashSet<String>,
) {
    let scanned: Vec<(String, Facts)> = candidates
        .par_iter()
        .map(|(path, source)| parse_worker_facts(path, source))
        .collect();
    for (path, rows) in scanned {
        parsed.insert(path.clone());
        facts.insert(path, rows);
    }
}
fn collect_class_facts(eligible: &[Eligible<'_>], facts: &mut FxHashMap<String, Facts>) -> FxHashSet<String> {
    let mut pending: Vec<(String, &SourceFile)> = eligible
        .iter()
        .filter(|(_, _, cached)| cached.is_none())
        .map(|(path, source, _)| (path.clone(), *source))
        .collect();
    let mut parsed = FxHashSet::default();
    loop {
        let (names, _) = settings(&settings_rows(facts));
        let (candidates, remaining): (Vec<_>, Vec<_>) = pending
            .into_iter()
            .partition(|(_, source)| may_define_settings(source.text(), &names));
        pending = remaining;
        if candidates.is_empty() {
            break;
        }
        scan_candidates(&candidates, facts, &mut parsed);
        if settings(&settings_rows(facts)).0.len() == names.len() {
            break;
        }
    }
    parsed
}
pub fn collect(sources: &Sources, outcomes: &Outcomes) -> FxHashMap<String, Facts> {
    let eligible: Vec<Eligible<'_>> = sources
        .iter()
        .filter(|(path, _)| path.ends_with(".py") && is_eligible(path) && !is_skipped(outcomes, path))
        .map(|(path, source)| (path.clone(), source, outcome_facts(outcomes, path)))
        .collect();
    let mut collected: FxHashMap<String, Facts> = eligible
        .iter()
        .filter_map(|(path, _, cached)| cached.clone().map(|rows| (path.clone(), rows)))
        .collect();
    let mut parsed = collect_class_facts(&eligible, &mut collected);
    let (names, _) = settings(&settings_rows(&collected));
    let candidates: Vec<(String, &SourceFile)> = eligible
        .iter()
        .filter(|(path, source, cached)| {
            cached.is_none() && !parsed.contains(path.as_str()) && may_call(source.text(), &names)
        })
        .map(|(path, source, _)| (path.clone(), *source))
        .collect();
    scan_candidates(&candidates, &mut collected, &mut parsed);
    collected.retain(|_, rows| !rows.is_empty());
    collected
}
