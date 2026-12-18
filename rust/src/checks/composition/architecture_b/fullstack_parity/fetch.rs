use std::sync::LazyLock;

use rayon::prelude::*;
use regex::{Captures, Regex};

use super::super::common::strip_js_comments;
use super::mounts::{CHECK_ID, Checked, Modules};
use super::python_facts::norm_route;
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
    cleaned[..start].matches('\n').count() + 1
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

fn fetch_mismatches(path: &str, text: &str, backend_paths: &Modules) -> Vec<Finding> {
    if is_test_path(path) {
        return Vec::new();
    }
    extract_fetches(text)
        .into_iter()
        .filter(|(normalized, _)| {
            !backend_paths.contains(normalized)
                && (!normalized.starts_with("/api/") || {
                    let stripped = normalized.strip_prefix("/api").unwrap_or(normalized);
                    !backend_paths.contains(stripped) && !backend_paths.contains(&format!("/v1{stripped}"))
                })
        })
        .map(|(normalized, line)| {
            Finding::code(
                path,
                line,
                CHECK_ID,
                Severity::Warning,
                format!("frontend fetch('{normalized}') does not match any backend FastAPI route"),
            )
        })
        .collect()
}

pub(super) fn script_findings(graph: &ImportGraph, checked: &Checked, backend_paths: &Modules) -> Vec<Finding> {
    if backend_paths.is_empty() {
        return Vec::new();
    }
    let mut scripts: Vec<&String> = graph
        .sources
        .keys()
        .filter(|path| checked.contains(*path) && is_script(path))
        .collect();
    scripts.sort_unstable();
    scripts
        .par_iter()
        .flat_map_iter(|path| fetch_mismatches(path, graph.sources[*path].text(), backend_paths).into_iter())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::mounts::Modules;
    use super::super::rust_facts::analyze_rust;
    use super::fetch_mismatches;

    fn lines(backend: &str, client: &str) -> Vec<usize> {
        let paths: Modules = analyze_rust("src/main.rs", backend)
            .into_iter()
            .flat_map(|facts| facts.routes)
            .map(|route| route.path)
            .collect();
        fetch_mismatches("web/client.ts", client, &paths)
            .into_iter()
            .map(|finding| finding.line)
            .collect()
    }

    #[test]
    fn axum_nested_params_match_concat_and_report_mismatches() {
        let backend = concat!(
            "use axum::{Router, routing::get};\n",
            "fn app() -> Router { Router::new().nest(\"/api\", Router::new().route(\"/users/:id\", get(show))) }\n"
        );
        let client = concat!(
            "const ok = (id: string) => fetch(\"/api/users/\" + id);\n",
            "const bad = () => fetch(\"/api/orders\");\n"
        );
        assert_eq!(lines(backend, client), [2]);
    }

    #[test]
    fn actix_attributes_and_resources_match_templates() {
        let backend = concat!(
            "use actix_web::{get, web};\n",
            "#[get(\"/api/users/{id}\")]\nasync fn show() {}\n",
            "fn health() -> web::Resource { web::resource(\"/api/health\") }\n"
        );
        let client = concat!(
            "const ok = (id: string) => fetch(`/api/users/${id}`);\n",
            "const health = () => fetch(\"/api/health\");\n",
            "const bad = () => fetch(\"/api/missing\");\n"
        );
        assert_eq!(lines(backend, client), [3]);
    }

    #[test]
    fn rocket_params_env_keys_and_test_scopes() {
        let source = concat!(
            "#[get(\"/api/users/<id>\")]\nfn show() {}\n",
            "fn config() { let _ = std::env::var(\"DATABASE_URL\"); }\n",
            "#[cfg(test)]\nmod tests { fn hidden() { let _ = env::var(\"TEST_KEY\"); } }\n",
            "mod tests { fn hidden_too() { let _ = env::var(\"OTHER_TEST_KEY\"); } }\n",
            "#[test]\nfn hidden_test() { let _ = env::var(\"ATTRIBUTE_TEST_KEY\"); }\n",
            "#[cfg(test)]\n#[get(\"/api/hidden\")]\nfn hidden_route() {}\n"
        );
        let facts = analyze_rust("src/main.rs", source).expect("Rust facts");
        assert_eq!(facts.routes.len(), 1);
        assert_eq!(facts.routes[0].path, "/api/users/{}");
        assert!(facts.settings.env_keys.contains_key("DATABASE_URL"));
        assert!(!facts.settings.env_keys.contains_key("TEST_KEY"));
        assert!(!facts.settings.env_keys.contains_key("OTHER_TEST_KEY"));
        assert!(!facts.settings.env_keys.contains_key("ATTRIBUTE_TEST_KEY"));
        assert!(analyze_rust("src/tests_support.rs", source).is_none());
        assert!(analyze_rust("src/main.rs", "fn main() {}").is_none());
    }
}
