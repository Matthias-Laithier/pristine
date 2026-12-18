mod literals;

use std::borrow::Cow;
use std::collections::BTreeMap;

use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::checks::definitions::{PathCheck, PathCheckContext};
use crate::imports::edges::{SourceFile, cwd_realpath};
use crate::imports::repository::graph::build_import_graph_arc_at;
use crate::reports::findings::{Finding, Severity};
use crate::reports::outcomes::{ContractHit, Outcome};
use literals::{MIN_DUPLICATE_FILES, extract_literals, is_eligible};

pub use literals::{CHECK_ID, extract_contract_hits};

type Occurrences<'a> = BTreeMap<(&'a str, &'a str, &'a str), BTreeMap<&'a str, usize>>;
type Extracted<'a> = (&'a str, &'static str, Cow<'a, [ContractHit]>);

pub const CHECK: PathCheck = PathCheck {
    check_id: CHECK_ID,
    title: "Scattered Contract Strings",
    summary: "Hardcoded contract string literals (length >= 4) duplicated across 2+ non-test files in web storage keys, /api/ or /vN/ route/fetch paths, TanStack queryKey arrays, and emit/publish/subscribe event topics. Pure constants/contracts/endpoints/keys modules and tests are exempt.",
    run,
};

fn source_hits<'a>(
    path: &'a str,
    source: &SourceFile,
    outcomes: &'a FxHashMap<String, Outcome>,
) -> Cow<'a, [ContractHit]> {
    let cached = match outcomes.get(path) {
        Some(Outcome::Checked(outcome)) => outcome.contract_hits.as_deref(),
        _ => None,
    };
    cached.map_or_else(
        || Cow::Owned(extract_literals(source.text(), path.ends_with(".py"))),
        Cow::Borrowed,
    )
}

fn extract_hits<'a>(
    sources: &'a FxHashMap<String, SourceFile>,
    outcomes: &'a FxHashMap<String, Outcome>,
) -> Vec<Extracted<'a>> {
    sources
        .par_iter()
        .filter_map(|(path, source)| {
            if !is_eligible(path) {
                return None;
            }
            let family = if path.ends_with(".py") { "python" } else { "script" };
            Some((path.as_str(), family, source_hits(path, source, outcomes)))
        })
        .collect()
}

fn literal_occurrences<'a>(extracted: &'a [Extracted<'a>]) -> Occurrences<'a> {
    let mut occurrences = Occurrences::default();
    for (path, family, hits) in extracted {
        for (kind, value, line) in hits.iter() {
            occurrences
                .entry((family, kind.as_str(), value.as_str()))
                .or_default()
                .insert(path, *line);
        }
    }
    occurrences
}

fn file_findings(value: &str, by_file: &BTreeMap<&str, usize>, checked: &FxHashSet<&str>) -> Vec<Finding> {
    by_file
        .iter()
        .filter(|(path, _)| checked.contains(*path))
        .map(|(path, line)| {
            Finding::code(
                *path,
                *line,
                CHECK_ID,
                Severity::Warning,
                format!(
                    "contract literal '{value}' is hardcoded in {} files; define once in a shared contract module and import it",
                    by_file.len()
                ),
            )
        })
        .collect()
}

fn duplicate_findings(occurrences: &Occurrences<'_>, checked: &FxHashSet<&str>) -> Vec<Finding> {
    let mut findings: Vec<Finding> = occurrences
        .iter()
        .filter(|(_, by_file)| by_file.len() >= MIN_DUPLICATE_FILES)
        .flat_map(|((_, _, value), by_file)| file_findings(value, by_file, checked))
        .collect();
    findings
        .sort_by(|left, right| (&left.path, left.line, &left.message).cmp(&(&right.path, right.line, &right.message)));
    findings
}

pub(super) fn run_at(paths: &[String], current: &str, outcomes: &FxHashMap<String, Outcome>) -> Vec<Finding> {
    let checked: FxHashSet<&str> = paths
        .iter()
        .filter(|path| is_eligible(path))
        .map(String::as_str)
        .collect();
    if checked.is_empty() {
        return Vec::new();
    }
    let graph = build_import_graph_arc_at(paths, current);
    let extracted = extract_hits(&graph.sources, outcomes);
    let occurrences = literal_occurrences(&extracted);
    duplicate_findings(&occurrences, &checked)
}

fn run(ctx: &PathCheckContext<'_>) -> Vec<Finding> {
    run_at(ctx.files, &cwd_realpath(), ctx.outcomes)
}
