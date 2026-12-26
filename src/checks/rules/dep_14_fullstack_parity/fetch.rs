use std::sync::LazyLock;

use rayon::prelude::*;
use regex::{Captures, Regex};

use super::mounts::{CHECK_ID, Checked, Modules};
use super::python_facts::norm_route;
use crate::checks::composition::architecture_b::common::strip_js_comments;
use crate::files::is_test_path;
use crate::imports::paths::basename;
use crate::imports::repository::session::ImportGraph;
use crate::reports::findings::{Finding, Severity};

static FETCH_API_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r#"\b(?:fetch|(?:axios|ky)\.(?:get|post|put|patch|delete|head|options|request))\s*(?:<[^>\n]+>\s*)?\(\s*(?:'(?P<lit_sq>/api/[^'"?\s]+)(?:\?[^'"]*)?'|"(?P<lit_dq>/api/[^'"?\s]+)(?:\?[^'"]*)?"|`(?P<tpl>/api/[A-Za-z0-9_-]+(?:/(?:[A-Za-z0-9_-]+|\$\{[^}]+\}))*)(?:\?[^`]*)?`)"#,
    )
    .ok()
});
static FETCH_CONCAT_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r#"\b(?:fetch|(?:axios|ky)\.(?:get|post|put|patch|delete|head|options|request))\s*(?:<[^>\n]+>\s*)?\(\s*(?:'(?P<concat_sq>/api/[^'"?\s]+)'\s*\+\s*[A-Za-z_$][A-Za-z0-9_$]*|"(?P<concat_dq>/api/[^'"?\s]+)"\s*\+\s*[A-Za-z_$][A-Za-z0-9_$]*)\s*[,)]"#,
    )
    .ok()
});
static CONCAT_TAIL_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"^\s*\+\s*[A-Za-z_$][A-Za-z0-9_$]*\s*[,)]"#).ok());

pub(super) fn is_script(path: &str) -> bool {
    let lower = path.to_lowercase();
    [".ts", ".tsx", ".js", ".jsx"]
        .iter()
        .any(|suffix| lower.ends_with(suffix))
        && !path.ends_with(".d.ts")
        && basename(path).trim_start_matches('.').contains('.')
}

fn line_at(cleaned: &str, start: usize) -> usize {
    memchr::memchr_iter(b'\n', &cleaned.as_bytes()[..start]).count() + 1
}

fn capture_call(cleaned: &str, captures: &Captures<'_>) -> Option<(String, usize)> {
    let whole = captures.get(0)?;
    let raw = ["lit_sq", "lit_dq", "tpl"]
        .into_iter()
        .find_map(|name| captures.name(name).map(|value| value.as_str()))?;
    if captures.name("tpl").is_none()
        && !whole.as_str().contains('?')
        && raw.ends_with('/')
        && CONCAT_TAIL_RE
            .as_ref()
            .is_some_and(|pattern| pattern.is_match(&cleaned[whole.end()..]))
    {
        return None;
    }
    Some((norm_route(&[raw]), line_at(cleaned, whole.start())))
}

fn capture_concat(cleaned: &str, captures: &Captures<'_>) -> Option<(String, usize)> {
    let whole = captures.get(0)?;
    let raw = ["concat_sq", "concat_dq"]
        .into_iter()
        .find_map(|name| captures.name(name).map(|value| value.as_str()))?;
    raw.ends_with('/')
        .then(|| (norm_route(&[&format!("{raw}{{}}")]), line_at(cleaned, whole.start())))
}

fn extract_fetches(text: &str) -> Vec<(String, usize)> {
    if !text.contains("/api/") || (!text.contains("fetch") && !text.contains("axios") && !text.contains("ky.")) {
        return Vec::new();
    }
    let (Some(fetch_api), Some(fetch_concat)) = (FETCH_API_RE.as_ref(), FETCH_CONCAT_RE.as_ref()) else {
        return Vec::new();
    };
    let cleaned = strip_js_comments(text);
    let calls: Vec<(String, usize)> = fetch_api
        .captures_iter(&cleaned)
        .filter_map(|captures| capture_call(&cleaned, &captures))
        .chain(
            fetch_concat
                .captures_iter(&cleaned)
                .filter_map(|captures| capture_concat(&cleaned, &captures)),
        )
        .collect();
    calls
}

fn matches_backend(normalized: &str, backend_paths: &Modules) -> bool {
    if backend_paths.contains(normalized) {
        return true;
    }
    normalized.starts_with("/api/") && {
        let stripped = normalized.strip_prefix("/api").unwrap_or(normalized);
        backend_paths.contains(stripped) || backend_paths.contains(&format!("/v1{stripped}"))
    }
}

pub(super) fn fetch_mismatches(
    path: &str,
    text: &str,
    backend_paths: &Modules,
    has_python_routes: bool,
) -> Vec<Finding> {
    if is_test_path(path) {
        return Vec::new();
    }
    let target_label = if has_python_routes {
        "backend FastAPI route"
    } else {
        "backend route"
    };
    extract_fetches(text)
        .into_iter()
        .filter(|(normalized, _)| !matches_backend(normalized, backend_paths))
        .map(|(normalized, line)| {
            Finding::code(
                path,
                line,
                CHECK_ID,
                Severity::Warning,
                format!("frontend fetch('{normalized}') does not match any {target_label}"),
            )
        })
        .collect()
}

pub(super) fn script_findings(
    graph: &ImportGraph,
    checked: &Checked,
    backend_paths: &Modules,
    has_python_routes: bool,
) -> Vec<Finding> {
    if backend_paths.is_empty() {
        return Vec::new();
    }
    let mut scripts: Vec<&String> = graph
        .sources
        .keys()
        .filter(|path| checked.contains(*path) && is_script(path) && !is_test_path(path))
        .collect();
    scripts.sort_unstable();
    if scripts.len() < 32 {
        return scripts
            .iter()
            .flat_map(|path| fetch_mismatches(path, graph.sources[*path].text(), backend_paths, has_python_routes))
            .collect();
    }
    scripts
        .par_iter()
        .flat_map_iter(|path| {
            fetch_mismatches(path, graph.sources[*path].text(), backend_paths, has_python_routes).into_iter()
        })
        .collect()
}
