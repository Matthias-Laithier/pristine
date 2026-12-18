mod mounts;
mod python_facts;
mod routes;

use std::sync::LazyLock;

use super::common::{absolute_path, strip_js_comments};
use crate::checks::definitions::{PathCheck, PathCheckContext};
use crate::files::is_test_path;
use crate::imports::edges::cwd_realpath;
use crate::imports::paths::basename;
use crate::imports::repository::graph::build_import_graph_arc_at;
use crate::imports::repository::roots::nearest_manifest_root;
use crate::imports::repository::session::ImportGraph;
use crate::reports::findings::{Finding, Severity};
use mounts::{CHECK_ID, Checked, Facts, Modules, Outcomes, Roots, is_skipped};
use mounts::{mount_prefixes, registered_modules};
use python_facts::{collect_python_facts, norm_route};
use rayon::prelude::*;
use regex::{Captures, Regex};
use routes::{duplicate_settings, route_findings, unregistered_routers};

pub const CHECK: PathCheck = PathCheck {
    check_id: CHECK_ID,
    title: "Full-Stack API and Settings Parity",
    summary: "Unregistered APIRouters, duplicate FastAPI routes, mismatched /api/ fetches, and duplicate BaseSettings.",
    run,
};

static FETCH_API_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r#"\b(?:fetch|(?:axios|ky)\.(?:get|post|put|patch|delete|head|options|request))\s*(?:<[^>\n]+>\s*)?\(\s*(?:'(?P<lit_sq>/api/[^'"?\s]+)(?:\?[^'"]*)?'|"(?P<lit_dq>/api/[^'"?\s]+)(?:\?[^'"]*)?"|`(?P<tpl>/api/[A-Za-z0-9_-]+(?:/(?:[A-Za-z0-9_-]+|\$\{[^}]+\}))*)(?:\?[^`]*)?`)"#,
    )
    .ok()
});

fn is_script(path: &str) -> bool {
    let lower = path.to_lowercase();
    [".ts", ".tsx", ".js", ".jsx"]
        .iter()
        .any(|suffix| lower.ends_with(suffix))
        && !path.ends_with(".d.ts")
        && basename(path).trim_start_matches('.').contains('.')
}

fn capture_call(cleaned: &str, captures: &Captures<'_>) -> Option<(String, usize)> {
    let whole = captures.get(0)?;
    let raw = ["lit_sq", "lit_dq", "tpl"]
        .into_iter()
        .find_map(|name| captures.name(name).map(|value| value.as_str()))?;
    let line = cleaned[..whole.start()].matches('\n').count() + 1;
    Some((norm_route(&[raw]), line))
}

fn extract_fetches(text: &str) -> Vec<(String, usize)> {
    if !text.contains("/api/") || (!text.contains("fetch") && !text.contains("axios") && !text.contains("ky.")) {
        return Vec::new();
    }
    let Some(fetch_api) = FETCH_API_RE.as_ref() else {
        return Vec::new();
    };
    let cleaned = strip_js_comments(text);
    fetch_api
        .captures_iter(&cleaned)
        .filter_map(|captures| capture_call(&cleaned, &captures))
        .collect()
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

fn script_findings(graph: &ImportGraph, checked: &Checked, backend_paths: &Modules) -> Vec<Finding> {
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

fn checked_set(paths: &[String], checked_paths: &[String], outcomes: &Outcomes) -> Option<Checked> {
    paths
        .iter()
        .any(|path| !is_skipped(outcomes, path) && (path.ends_with(".py") || is_script(path)))
        .then(|| {
            checked_paths
                .iter()
                .filter(|path| !is_skipped(outcomes, path))
                .cloned()
                .collect::<Checked>()
        })
        .filter(|checked| !checked.is_empty())
}

fn manifest_roots(facts: &Facts, current: &str) -> Roots {
    facts
        .keys()
        .map(|path| {
            (
                path.clone(),
                nearest_manifest_root(&absolute_path(current, path), &["pyproject.toml"]),
            )
        })
        .collect()
}

pub(super) fn run_at_with_outcomes(
    paths: &[String],
    checked_paths: &[String],
    current: &str,
    outcomes: &Outcomes,
) -> Vec<Finding> {
    let Some(checked) = checked_set(paths, checked_paths, outcomes) else {
        return Vec::new();
    };
    let graph = build_import_graph_arc_at(paths, current);
    let (facts, all_barrels) = collect_python_facts(&graph.sources, outcomes);
    let roots = manifest_roots(&facts, current);
    let (registered, barrels) = registered_modules(&facts, &all_barrels, &graph.edges);
    let mounted = mount_prefixes(&facts, &graph.edges, &barrels);
    let (duplicate_routes, backend_paths) = route_findings(&facts, &mounted, &roots, &checked);
    let mut findings = unregistered_routers(&facts, &registered, &roots, &checked);
    findings.extend(duplicate_settings(&facts, &roots, &checked));
    findings.extend(duplicate_routes);
    findings.extend(script_findings(&graph, &checked, &backend_paths));
    findings.sort_by(|left, right| {
        (&left.path, left.line, &left.check_id, &left.message).cmp(&(
            &right.path,
            right.line,
            &right.check_id,
            &right.message,
        ))
    });
    findings
}

fn run(ctx: &PathCheckContext<'_>) -> Vec<Finding> {
    run_at_with_outcomes(
        ctx.graph_files.unwrap_or(ctx.files),
        ctx.files,
        &cwd_realpath(),
        ctx.outcomes,
    )
}

#[cfg(test)]
pub(super) fn run_at(paths: &[String], checked_paths: &[String], current: &str) -> Vec<Finding> {
    run_at_with_outcomes(paths, checked_paths, current, &Default::default())
}
