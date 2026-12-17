use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use rayon::prelude::*;
use regex::{Captures, Regex};
use rustc_hash::FxHashMap;

use super::common::{is_test_str, strip_js_comments};
use crate::checks::definitions::{PathCheck, PathCheckContext};
use crate::files::is_test_path;
use crate::imports::edges::cwd_realpath;
use crate::imports::repository::graph::build_import_graph_at;
use crate::reports::findings::{Finding, Severity};
use crate::reports::outcomes::{ContractHit, Outcome};

pub const CHECK_ID: &str = "DEP-13";
const MIN_DUPLICATE_FILES: usize = 2;
const MIN_LITERAL_LENGTH: usize = 4;
const ELIGIBLE_SUFFIXES: &[&str] = &[".py", ".ts", ".tsx", ".js", ".jsx"];
const EXEMPT_STEMS: &[&str] = &["constants", "contracts", "endpoints", "keys"];

static PY_COMMENT_OR_STR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r##"(?s:\"\"\".*?\"\"\")|(?s:'''.*?''')|"(?:\\.|[^"\\\n])*"|'(?:\\.|[^'\\\n])*'|(#[^\n]*)"##)
        .expect("valid Python comment regex")
});
static STORAGE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"\b(?:localStorage|sessionStorage)\s*\.\s*(?:getItem|setItem|removeItem)\s*\(\s*(?:'(?P<sq>[^'"\n]{4,})'|"(?P<dq>[^'"\n]{4,})")"#,
    )
    .expect("valid storage contract regex")
});
static API_PATH_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?:@[\w.]+\.(?:get|post|put|patch|delete)|\bfetch)\s*\(\s*(?:'(?P<sq>/(?:api|v\d+)/[A-Za-z0-9_/{}-]+)'|"(?P<dq>/(?:api|v\d+)/[A-Za-z0-9_/{}-]+)"|`(?P<bq>/(?:api|v\d+)/[A-Za-z0-9_/{}-]+)`)"#,
    )
    .expect("valid API contract regex")
});
static API_VERSION_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"/v\d+/").expect("valid API version regex"));
static QUERY_KEY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"\bqueryKey\s*:\s*\[\s*(?:'(?P<sq>[^'"\n]{4,})'|"(?P<dq>[^'"\n]{4,})")"#)
        .expect("valid query key contract regex")
});
static EVENT_TOPIC_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"\b(?:emit|publish|subscribe)\s*\(\s*(?:'(?P<sq>[a-z][a-z0-9_.:-]{3,})'|"(?P<dq>[a-z][a-z0-9_.:-]{3,})")"#,
    )
    .expect("valid event contract regex")
});

fn is_eligible(path: &str) -> bool {
    let slash = path.rfind('/').map_or(-1, |index| index as isize);
    let dot = path.rfind('.').map_or(-1, |index| index as isize);
    if dot <= slash {
        return false;
    }
    let dot = dot as usize;
    let suffix = path[dot..].to_lowercase();
    if !ELIGIBLE_SUFFIXES.contains(&suffix.as_str()) || path.to_lowercase().ends_with(".d.ts") {
        return false;
    }
    let stem_start = (slash + 1) as usize;
    if EXEMPT_STEMS.contains(&path[stem_start..dot].to_lowercase().as_str()) {
        return false;
    }
    if path.contains("//") || path.ends_with('/') {
        return !is_test_path(path);
    }
    !is_test_str(path)
}

fn strip_python_comments(text: &str) -> String {
    if !text.contains('#') {
        return text.to_string();
    }
    PY_COMMENT_OR_STR
        .replace_all(text, |captures: &Captures<'_>| {
            if captures.get(1).is_some() {
                String::new()
            } else {
                captures[0].to_string()
            }
        })
        .into_owned()
}

fn capture_value<'a>(captures: &'a Captures<'a>) -> Option<&'a str> {
    ["sq", "dq", "bq"]
        .into_iter()
        .find_map(|name| captures.name(name).map(|value| value.as_str()))
}

fn pattern_hits(
    cleaned: &str,
    pattern: &Regex,
    kind: &str,
    found: &mut Vec<ContractHit>,
    indices: &mut FxHashMap<(String, String), usize>,
) {
    let mut line = 1usize;
    let mut last_pos = 0usize;
    for captures in pattern.captures_iter(cleaned) {
        let Some(whole) = captures.get(0) else {
            continue;
        };
        let start = whole.start();
        line += cleaned[last_pos..start].matches('\n').count();
        last_pos = start;
        let Some(value) = capture_value(&captures) else {
            continue;
        };
        if value.chars().count() < MIN_LITERAL_LENGTH {
            continue;
        }
        let key = (kind.to_string(), value.to_string());
        if let Some(&index) = indices.get(&key) {
            found[index].2 = found[index].2.min(line);
        } else {
            indices.insert(key, found.len());
            found.push((kind.to_string(), value.to_string(), line));
        }
    }
}

fn active_patterns(text: &str, is_python: bool) -> Vec<(&'static str, &'static Regex)> {
    let mut active = Vec::new();
    if !is_python && (text.contains("localStorage") || text.contains("sessionStorage")) {
        active.push(("storage", &*STORAGE_RE));
    }
    if (text.contains('@') || text.contains("fetch"))
        && (text.contains("/api/") || (text.contains("/v") && API_VERSION_RE.is_match(text)))
    {
        active.push(("route", &*API_PATH_RE));
    }
    if !is_python && text.contains("queryKey") {
        active.push(("queryKey", &*QUERY_KEY_RE));
    }
    if text.contains("emit") || text.contains("publish") || text.contains("subscribe") {
        active.push(("event", &*EVENT_TOPIC_RE));
    }
    active
}

fn extract_literals(text: &str, is_python: bool) -> Vec<ContractHit> {
    let patterns = active_patterns(text, is_python);
    if patterns.is_empty() {
        return Vec::new();
    }
    let cleaned = if is_python {
        strip_python_comments(text)
    } else {
        strip_js_comments(text)
    };
    let mut found = Vec::new();
    let mut indices = FxHashMap::default();
    for (kind, pattern) in patterns {
        pattern_hits(&cleaned, pattern, kind, &mut found, &mut indices);
    }
    found
}

/// Extract contract literals for the engine's per-file outcome cache.
pub fn extract_contract_hits(path: &str, text: &str) -> Vec<ContractHit> {
    if is_eligible(path) {
        extract_literals(text, path.ends_with(".py"))
    } else {
        Vec::new()
    }
}

pub(super) fn run_at(paths: &[String], current: &str, outcomes: &FxHashMap<String, Outcome>) -> Vec<Finding> {
    let checked: BTreeSet<String> = paths.iter().filter(|path| is_eligible(path)).cloned().collect();
    if checked.is_empty() {
        return Vec::new();
    }
    let graph = build_import_graph_at(paths, current, None);
    let extracted: Vec<(String, String, Vec<ContractHit>)> = graph
        .sources
        .par_iter()
        .filter_map(|(path, source)| {
            if !is_eligible(path) {
                return None;
            }
            let cached = match outcomes.get(path) {
                Some(Outcome::Checked(outcome)) => outcome.contract_hits.clone(),
                _ => None,
            };
            let hits = cached.unwrap_or_else(|| extract_literals(source.text(), path.ends_with(".py")));
            let family = if path.ends_with(".py") { "python" } else { "script" };
            Some((path.clone(), family.to_string(), hits))
        })
        .collect();
    let mut occurrences: BTreeMap<(String, String, String), BTreeMap<String, usize>> = BTreeMap::new();
    for (path, family, hits) in extracted {
        for (kind, value, line) in hits {
            occurrences
                .entry((family.clone(), kind, value))
                .or_default()
                .insert(path.clone(), line);
        }
    }
    let mut findings = Vec::new();
    for ((_, _, value), by_file) in occurrences {
        if by_file.len() < MIN_DUPLICATE_FILES {
            continue;
        }
        let file_count = by_file.len();
        for (path, line) in by_file {
            if !checked.contains(&path) {
                continue;
            }
            findings.push(Finding::code(
                path,
                line,
                CHECK_ID,
                Severity::Warning,
                format!(
                    "contract literal '{value}' is hardcoded in {file_count} files; define once in a shared contract module and import it"
                ),
            ));
        }
    }
    findings
        .sort_by(|left, right| (&left.path, left.line, &left.message).cmp(&(&right.path, right.line, &right.message)));
    findings
}

fn run(ctx: &PathCheckContext<'_>) -> Vec<Finding> {
    run_at(ctx.files, &cwd_realpath(), ctx.outcomes)
}

pub const CHECK: PathCheck = PathCheck {
    check_id: CHECK_ID,
    title: "Scattered Contract Strings",
    summary: "Hardcoded contract string literals (length >= 4) duplicated across 2+ non-test files in web storage keys, /api/ or /vN/ route/fetch paths, TanStack queryKey arrays, and emit/publish/subscribe event topics. Pure constants/contracts/endpoints/keys modules and tests are exempt.",
    run,
};
