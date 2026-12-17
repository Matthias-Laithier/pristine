mod python_facts;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::FxHashSet;

use super::common::{absolute_path, strip_js_comments};
use crate::checks::definitions::{PathCheck, PathCheckContext};
use crate::files::is_test_path;
use crate::imports::edges::{ImportEdge, cwd_realpath};
use crate::imports::paths::basename;
use crate::imports::repository::graph::build_import_graph_at;
use crate::imports::repository::roots::nearest_manifest_root;
use crate::reports::findings::{Finding, Severity};
use python_facts::{PyFacts, collect_python_facts, file_router_prefix, norm_route};

pub const CHECK_ID: &str = "DEP-14";

static FETCH_API_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"\b(?:fetch|(?:axios|ky)\.(?:get|post|put|patch|delete|head|options|request))\s*(?:<[^>\n]+>\s*)?\(\s*(?:'(?P<lit_sq>/api/[^'"?\s]+)(?:\?[^'"]*)?'|"(?P<lit_dq>/api/[^'"?\s]+)(?:\?[^'"]*)?"|`(?P<tpl>/api/[A-Za-z0-9_-]+(?:/(?:[A-Za-z0-9_-]+|\$\{[^}]+\}))*)(?:\?[^`]*)?`)"#,
    )
    .expect("valid frontend fetch regex")
});

fn is_script(path: &str) -> bool {
    let lower = path.to_lowercase();
    [".ts", ".tsx", ".js", ".jsx"]
        .iter()
        .any(|suffix| lower.ends_with(suffix))
        && !path.ends_with(".d.ts")
        && basename(path).trim_start_matches('.').contains('.')
}

fn registered_modules(
    facts: &BTreeMap<String, PyFacts>,
    all_barrels: &FxHashSet<String>,
    edges: &[ImportEdge],
) -> (FxHashSet<String>, FxHashSet<String>) {
    let apps: FxHashSet<String> = facts
        .iter()
        .filter(|(_, info)| info.has_include)
        .map(|(path, _)| path.clone())
        .collect();
    if apps.is_empty() {
        return (FxHashSet::default(), FxHashSet::default());
    }
    let mut registered: FxHashSet<String> = edges
        .iter()
        .filter(|edge| apps.contains(&edge.source))
        .map(|edge| edge.target.clone())
        .collect();
    for edge in edges {
        if registered.contains(&edge.source) && all_barrels.contains(&edge.source) {
            registered.insert(edge.target.clone());
        }
    }
    let barrels = registered
        .iter()
        .filter(|path| all_barrels.contains(*path))
        .cloned()
        .collect();
    (registered, barrels)
}

fn mount_prefixes(
    facts: &BTreeMap<String, PyFacts>,
    edges: &[ImportEdge],
    barrels: &FxHashSet<String>,
) -> BTreeMap<(String, String), BTreeSet<String>> {
    let apps: FxHashSet<String> = facts
        .iter()
        .filter(|(_, info)| !info.mounts.is_empty())
        .map(|(path, _)| path.clone())
        .collect();
    if apps.is_empty() {
        return BTreeMap::new();
    }
    let mut by_line: BTreeMap<(String, usize), BTreeSet<String>> = BTreeMap::new();
    let mut barrel_out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for edge in edges {
        if apps.contains(&edge.source) {
            by_line
                .entry((edge.source.clone(), edge.line))
                .or_default()
                .insert(edge.target.clone());
        }
        if barrels.contains(&edge.source) {
            barrel_out
                .entry(edge.source.clone())
                .or_default()
                .insert(edge.target.clone());
        }
    }
    let mut mounted: BTreeMap<(String, String), BTreeSet<String>> = BTreeMap::new();
    for (path, info) in facts {
        for (argument, prefix) in &info.mounts {
            let (head, tail, has_dot) = argument
                .split_once('.')
                .map_or((argument.as_str(), "", false), |(head, tail)| (head, tail, true));
            if !has_dot && info.routers.contains_key(head) {
                mounted
                    .entry((path.clone(), head.to_string()))
                    .or_default()
                    .insert(prefix.clone());
            }
            let Some((line, imported_symbol)) = info.imports.get(head) else {
                continue;
            };
            let targets = by_line.get(&(path.clone(), *line));
            let mut expanded = targets.cloned().unwrap_or_default();
            if let Some(targets) = targets {
                for target in targets {
                    if barrels.contains(target)
                        && let Some(outputs) = barrel_out.get(target)
                    {
                        expanded.extend(outputs.iter().cloned());
                    }
                }
            }
            let symbol = if has_dot {
                Some(tail.rsplit('.').next().unwrap_or("").to_string())
            } else {
                imported_symbol.clone()
            };
            for module in expanded {
                let key = symbol
                    .as_ref()
                    .filter(|symbol| {
                        facts
                            .get(&module)
                            .is_some_and(|info| info.routers.contains_key(*symbol))
                    })
                    .cloned()
                    .unwrap_or_else(|| "*".to_string());
                mounted.entry((module, key)).or_default().insert(prefix.clone());
            }
        }
    }
    mounted
}

fn route_findings(
    facts: &BTreeMap<String, PyFacts>,
    mounted: &BTreeMap<(String, String), BTreeSet<String>>,
    roots: &BTreeMap<String, String>,
    checked: &BTreeSet<String>,
) -> (Vec<Finding>, FxHashSet<String>) {
    let mut sites: BTreeMap<(String, String, String), Vec<(String, usize)>> = BTreeMap::new();
    let file_prefixes: BTreeMap<String, String> = facts
        .iter()
        .filter(|(_, info)| !info.routes.is_empty())
        .filter_map(|(path, _)| file_router_prefix(path).map(|prefix| (path.clone(), prefix)))
        .collect();
    for (path, info) in facts {
        for (receiver, method, raw, line) in &info.routes {
            let router_prefix = info
                .routers
                .get(receiver)
                .map(|(_, prefix)| prefix.as_str())
                .unwrap_or("");
            let file_prefix = file_prefixes.get(path);
            let mut prefixes = BTreeSet::new();
            if let Some(prefix) = file_prefix {
                prefixes.insert(prefix.clone());
            } else if let Some(found) = mounted
                .get(&(path.clone(), receiver.clone()))
                .filter(|prefixes| !prefixes.is_empty())
                .or_else(|| {
                    mounted
                        .get(&(path.clone(), "*".to_string()))
                        .filter(|prefixes| !prefixes.is_empty())
                })
            {
                prefixes.extend(found.iter().cloned());
            } else {
                prefixes.insert(String::new());
            }
            for mount in prefixes {
                if !raw.starts_with('/')
                    && !router_prefix.starts_with('/')
                    && !mount.starts_with('/')
                    && file_prefix.is_none()
                {
                    continue;
                }
                let route = norm_route(&[&mount, router_prefix, raw]);
                sites
                    .entry((roots[path].clone(), method.clone(), route))
                    .or_default()
                    .push((path.clone(), *line));
            }
        }
    }
    let mut findings = Vec::new();
    for ((_, method, route), entries) in &sites {
        if entries.len() <= 1 {
            continue;
        }
        for (path, line) in entries {
            if !checked.contains(path) {
                continue;
            }
            let mut others: BTreeSet<String> = entries
                .iter()
                .filter(|(other, _)| other != path)
                .map(|(other, _)| other.clone())
                .collect();
            if others.is_empty() {
                others.insert(path.clone());
            }
            let others = others.into_iter().collect::<Vec<_>>().join(", ");
            findings.push(Finding::code(
                path,
                *line,
                CHECK_ID,
                Severity::Error,
                format!("duplicate FastAPI route '{method} {route}' (also defined in {others})"),
            ));
        }
    }
    let backend_paths = sites.keys().map(|(_, _, route)| route.clone()).collect();
    (findings, backend_paths)
}

fn unregistered_routers(
    facts: &BTreeMap<String, PyFacts>,
    registered: &FxHashSet<String>,
    roots: &BTreeMap<String, String>,
    checked: &BTreeSet<String>,
) -> Vec<Finding> {
    let static_apps: FxHashSet<String> = facts
        .iter()
        .filter(|(_, info)| info.has_include)
        .map(|(path, _)| roots[path].clone())
        .collect();
    let mut findings = Vec::new();
    for (path, info) in facts {
        if !checked.contains(path)
            || info.routers.is_empty()
            || info.has_include
            || registered.contains(path)
            || !static_apps.contains(&roots[path])
            || file_router_prefix(path).is_some()
        {
            continue;
        }
        for (router, (line, _)) in &info.routers {
            if info.routes.iter().any(|(receiver, _, _, _)| receiver == router) {
                findings.push(Finding::code(
                    path,
                    *line,
                    CHECK_ID,
                    Severity::Error,
                    format!("APIRouter '{router}' defines routes but is never registered with include_router()"),
                ));
            }
        }
    }
    findings
}

fn duplicate_settings(
    facts: &BTreeMap<String, PyFacts>,
    roots: &BTreeMap<String, String>,
    checked: &BTreeSet<String>,
) -> Vec<Finding> {
    let mut by_key: BTreeMap<(String, String), BTreeMap<String, (usize, String)>> = BTreeMap::new();
    for (path, info) in facts {
        for (key, entry) in &info.settings {
            by_key
                .entry((roots[path].clone(), key.clone()))
                .or_default()
                .insert(path.clone(), entry.clone());
        }
    }
    let mut findings = Vec::new();
    for files in by_key.values() {
        if files.len() <= 1 {
            continue;
        }
        for (path, (line, raw)) in files {
            if !checked.contains(path) {
                continue;
            }
            let others = files
                .keys()
                .filter(|other| *other != path)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            findings.push(Finding::code(
                path,
                *line,
                CHECK_ID,
                Severity::Warning,
                format!("BaseSettings field '{raw}' is also declared in {others}; consolidate env settings"),
            ));
        }
    }
    findings
}

fn matches_backend(normalized: &str, backend_paths: &FxHashSet<String>) -> bool {
    if backend_paths.contains(normalized) {
        return true;
    }
    if !normalized.starts_with("/api/") {
        return false;
    }
    let stripped = normalized.strip_prefix("/api").unwrap_or(normalized);
    backend_paths.contains(stripped) || backend_paths.contains(&format!("/v1{stripped}"))
}

fn extract_fetches(text: &str) -> Vec<(String, usize)> {
    if !text.contains("/api/") || (!text.contains("fetch") && !text.contains("axios") && !text.contains("ky.")) {
        return Vec::new();
    }
    let cleaned = strip_js_comments(text);
    let mut calls = Vec::new();
    for captures in FETCH_API_RE.captures_iter(&cleaned) {
        let Some(whole) = captures.get(0) else {
            continue;
        };
        let raw = ["lit_sq", "lit_dq", "tpl"]
            .into_iter()
            .find_map(|name| captures.name(name).map(|value| value.as_str()));
        let Some(raw) = raw else {
            continue;
        };
        calls.push((norm_route(&[raw]), cleaned[..whole.start()].matches('\n').count() + 1));
    }
    calls
}

fn fetch_mismatches(path: &str, text: &str, backend_paths: &FxHashSet<String>) -> Vec<Finding> {
    let calls = extract_fetches(text);
    if !calls.is_empty() && is_test_path(path) {
        return Vec::new();
    }
    calls
        .into_iter()
        .filter(|(normalized, _)| !matches_backend(normalized, backend_paths))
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

pub(super) fn run_at(paths: &[String], checked_paths: &[String], current: &str) -> Vec<Finding> {
    if !paths.iter().any(|path| path.ends_with(".py") || is_script(path)) {
        return Vec::new();
    }
    let checked: BTreeSet<String> = checked_paths.iter().cloned().collect();
    let graph = build_import_graph_at(paths, current, None);
    let (facts, all_barrels) = collect_python_facts(&graph.sources);
    if facts.is_empty() {
        return Vec::new();
    }
    let (registered, barrels) = registered_modules(&facts, &all_barrels, &graph.edges);
    let roots: BTreeMap<String, String> = facts
        .keys()
        .map(|path| {
            (
                path.clone(),
                nearest_manifest_root(&absolute_path(current, path), &["pyproject.toml"]),
            )
        })
        .collect();
    let (duplicate_routes, backend_paths) = route_findings(
        &facts,
        &mount_prefixes(&facts, &graph.edges, &barrels),
        &roots,
        &checked,
    );
    let mut findings = unregistered_routers(&facts, &registered, &roots, &checked);
    findings.extend(duplicate_settings(&facts, &roots, &checked));
    findings.extend(duplicate_routes);
    if !backend_paths.is_empty() {
        let mut scripts: Vec<&String> = graph
            .sources
            .keys()
            .filter(|path| checked.contains(*path) && is_script(path))
            .collect();
        scripts.sort_unstable();
        for path in scripts {
            findings.extend(fetch_mismatches(path, graph.sources[path].text(), &backend_paths));
        }
    }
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
    run_at(ctx.graph_files.unwrap_or(ctx.files), ctx.files, &cwd_realpath())
}

pub const CHECK: PathCheck = PathCheck {
    check_id: CHECK_ID,
    title: "Full-Stack API and Settings Parity",
    summary: "Unregistered APIRouters, duplicate FastAPI routes, mismatched /api/ fetches, and duplicate BaseSettings.",
    run,
};
