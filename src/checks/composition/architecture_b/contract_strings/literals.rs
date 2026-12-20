pub const CHECK_ID: &str = "DEP-13";
pub(crate) const MIN_DUPLICATE_FILES: usize = 2;
pub(super) const MIN_LITERAL_LENGTH: usize = 4;
pub(super) const ELIGIBLE_SUFFIXES: &[&str] = &[".py", ".ts", ".tsx", ".js", ".jsx", ".rs"];
pub(super) const EXEMPT_STEMS: &[&str] = &["constants", "contracts", "endpoints", "keys"];
pub(super) const ROUTE_VALUE_PATTERN: &str = r"/(?:api|v\d+)/[A-Za-z0-9_/{}-]+";
pub(super) const EVENT_VALUE_PATTERN: &str = r"[a-z][a-z0-9_.:-]{3,}";

use std::borrow::Cow;
use std::path::Path;
use std::sync::LazyLock;

use regex::{Captures, Regex};
use rustc_hash::FxHashMap;

use super::super::common::{ends_with_ignore_ascii_case, is_test_str, strip_js_comments};
use crate::files::is_test_path;
use crate::imports::rust_imports::is_rust_test_support;
use crate::reports::outcomes::ContractHit;
use crate::syntax::Language;

static PY_COMMENT_OR_STR: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r##"(?s:\"\"\".*?\"\"\")|(?s:'''.*?''')|"(?:\\.|[^"\\\n])*"|'(?:\\.|[^'\\\n])*'|(#[^\n]*)"##).ok()
});
static STORAGE_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r#"\b(?:localStorage|sessionStorage)\s*\.\s*(?:getItem|setItem|removeItem)\s*\(\s*(?:'(?P<sq>[^'"\n]{4,})'|"(?P<dq>[^'"\n]{4,})")"#,
    )
    .ok()
});
static API_PATH_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(&format!(
        r##"(?:@[\w.]+\.(?:get|post|put|patch|delete)|\bfetch)\s*\(\s*(?:'(?P<sq>{0})'|"(?P<dq>{0})"|`(?P<bq>{0})`)"##,
        ROUTE_VALUE_PATTERN
    ))
    .ok()
});
static API_VERSION_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"/v\d+/").ok());
static QUERY_KEY_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"\bqueryKey\s*:\s*\[\s*(?:'(?P<sq>[^'"\n]{4,})'|"(?P<dq>[^'"\n]{4,})")"#).ok());
static EVENT_TOPIC_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(&format!(
        r##"\b(?:emit|publish|subscribe)\s*\(\s*(?:'(?P<sq>{0})'|"(?P<dq>{0})")"##,
        EVENT_VALUE_PATTERN
    ))
    .ok()
});

fn eligible_name(path: &str, suffix: &str, stem: &str) -> bool {
    if path.is_ascii() {
        return ELIGIBLE_SUFFIXES.iter().any(|e| suffix.eq_ignore_ascii_case(e))
            && !ends_with_ignore_ascii_case(path, ".d.ts")
            && !(suffix.eq_ignore_ascii_case(".rs") && is_rust_test_support(path))
            && !EXEMPT_STEMS.iter().any(|e| stem.eq_ignore_ascii_case(e));
    }
    let lower_suffix = suffix.to_lowercase();
    ELIGIBLE_SUFFIXES.contains(&lower_suffix.as_str())
        && !path.to_lowercase().ends_with(".d.ts")
        && !(lower_suffix == ".rs" && is_rust_test_support(path))
        && !EXEMPT_STEMS.contains(&stem.to_lowercase().as_str())
}

pub(crate) fn is_eligible(path: &str) -> bool {
    let stem_start = path.rfind('/').map_or(0, |index| index + 1);
    let Some(dot) = path.rfind('.').filter(|dot| *dot >= stem_start) else {
        return false;
    };
    if !eligible_name(path, &path[dot..], &path[stem_start..dot]) {
        return false;
    }
    if path.contains("//") || path.ends_with('/') {
        return !is_test_path(path);
    }
    !is_test_str(path)
}

fn strip_python_comments(text: &str) -> Cow<'_, str> {
    if !text.contains('#') {
        return Cow::Borrowed(text);
    }
    let Some(pattern) = PY_COMMENT_OR_STR.as_ref() else {
        return Cow::Borrowed(text);
    };
    Cow::Owned(
        pattern
            .replace_all(text, |captures: &Captures<'_>| {
                if captures.get(1).is_some() {
                    String::new()
                } else {
                    captures[0].to_string()
                }
            })
            .into_owned(),
    )
}

fn capture_value<'h>(captures: &Captures<'h>) -> Option<&'h str> {
    ["sq", "dq", "bq"]
        .into_iter()
        .find_map(|name| captures.name(name).map(|value| value.as_str()))
}

pub(super) type HitIndices<'a> = FxHashMap<(&'a str, &'static str), usize>;

pub(super) fn record_hit<'a>(
    found: &mut Vec<ContractHit>,
    indices: &mut HitIndices<'a>,
    kind: &'static str,
    value: &'a str,
    line: usize,
) {
    if value.chars().count() < MIN_LITERAL_LENGTH {
        return;
    }
    if let Some(&index) = indices.get(&(value, kind)) {
        found[index].2 = found[index].2.min(line);
    } else {
        indices.insert((value, kind), found.len());
        found.push((kind.to_string(), value.to_string(), line));
    }
}

fn pattern_hits<'a>(
    cleaned: &'a str,
    pattern: &Regex,
    kind: &'static str,
    found: &mut Vec<ContractHit>,
    indices: &mut HitIndices<'a>,
) {
    let mut line = 1usize;
    let mut last_pos = 0usize;
    for captures in pattern.captures_iter(cleaned) {
        let Some(whole) = captures.get(0) else {
            continue;
        };
        let start = whole.start();
        line += memchr::memchr_iter(b'\n', &cleaned.as_bytes()[last_pos..start]).count();
        last_pos = start;
        let Some(value) = capture_value(&captures) else {
            continue;
        };
        record_hit(found, indices, kind, value, line);
    }
}

fn active_patterns(text: &str, is_python: bool) -> Vec<(&'static str, &'static Regex)> {
    let storage = !is_python && (text.contains("localStorage") || text.contains("sessionStorage"));
    let route = (text.contains('@') || text.contains("fetch"))
        && (text.contains("/api/")
            || (text.contains("/v") && API_VERSION_RE.as_ref().is_some_and(|regex| regex.is_match(text))));
    let event = text.contains("emit") || text.contains("publish") || text.contains("subscribe");
    [
        (storage, "storage", &STORAGE_RE),
        (route, "route", &API_PATH_RE),
        (!is_python && text.contains("queryKey"), "queryKey", &QUERY_KEY_RE),
        (event, "event", &EVENT_TOPIC_RE),
    ]
    .into_iter()
    .filter_map(|(enabled, name, pattern)| {
        enabled
            .then_some(pattern)
            .and_then(|pattern| pattern.as_ref())
            .map(|regex| (name, regex))
    })
    .collect()
}

pub(super) fn extract_literals(text: &str, is_python: bool) -> Vec<ContractHit> {
    let patterns = active_patterns(text, is_python);
    if patterns.is_empty() {
        return Vec::new();
    }
    let cleaned = if is_python {
        strip_python_comments(text)
    } else if !text.contains("//") && !text.contains("/*") {
        Cow::Borrowed(text)
    } else {
        Cow::Owned(strip_js_comments(text))
    };
    let mut found = Vec::new();
    let mut indices = FxHashMap::default();
    for (kind, pattern) in patterns {
        pattern_hits(&cleaned, pattern, kind, &mut found, &mut indices);
    }
    found
}

pub fn extract_contract_hits(path: &str, text: &str) -> Vec<ContractHit> {
    if !is_eligible(path) {
        return Vec::new();
    }
    if Language::from_path(Path::new(path)) == Some(Language::Rust) {
        return super::rust::extract(text);
    }
    extract_literals(text, path.ends_with(".py"))
}
