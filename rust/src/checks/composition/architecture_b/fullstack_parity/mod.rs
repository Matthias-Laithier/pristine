mod fetch;
mod mounts;
mod python_facts;
mod routes;
mod rust_facts;

use std::collections::BTreeMap;

use rayon::prelude::*;
use rustc_hash::FxHashMap;

use super::common::absolute_path;
use crate::checks::definitions::{PathCheck, PathCheckContext};
use crate::imports::edges::{SourceFile, cwd_realpath};
use crate::imports::repository::graph::build_import_graph_arc_at;
use crate::imports::repository::roots::nearest_manifest_root;
use crate::reports::findings::{Finding, Severity};
use fetch::{is_script, script_findings};
use mounts::{CHECK_ID, Checked, Facts, Modules, Outcomes, Roots, RustFacts, RustFactsMap, is_skipped};
use mounts::{mount_prefixes, registered_modules};
use python_facts::collect_python_facts;
use routes::{duplicate_settings, route_findings, unregistered_routers};
use rust_facts::analyze_rust;

pub const CHECK: PathCheck = PathCheck {
    check_id: CHECK_ID,
    title: "Full-Stack API and Settings Parity",
    summary: "Unregistered APIRouters, duplicate FastAPI routes, mismatched /api/ fetches, and duplicate BaseSettings.",
    run,
};

fn checked_set(paths: &[String], checked_paths: &[String], outcomes: &Outcomes) -> Option<Checked> {
    paths
        .iter()
        .any(|path| !is_skipped(outcomes, path) && (path.ends_with(".py") || path.ends_with(".rs") || is_script(path)))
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

fn collect_rust_facts(sources: &FxHashMap<String, SourceFile>, outcomes: &Outcomes) -> RustFactsMap {
    let mut paths: Vec<String> = sources
        .keys()
        .filter(|path| path.ends_with(".rs") && !is_skipped(outcomes, path))
        .cloned()
        .collect();
    paths.sort_unstable();
    let scanned: Vec<(String, Option<RustFacts>)> = paths
        .par_iter()
        .map(|path| (path.clone(), analyze_rust(path, sources[path].text())))
        .collect();
    scanned
        .into_iter()
        .filter_map(|(path, facts)| facts.map(|facts| (path, facts)))
        .collect()
}

fn rust_backend_paths(facts: &RustFactsMap) -> Modules {
    facts
        .values()
        .flat_map(|info| info.routes.iter().map(|route| route.path.clone()))
        .collect()
}

fn rust_roots(facts: &RustFactsMap, current: &str) -> Roots {
    facts
        .keys()
        .map(|path| {
            (
                path.clone(),
                nearest_manifest_root(&absolute_path(current, path), &["Cargo.toml"]),
            )
        })
        .collect()
}

fn rust_setting_finding(path: &str, line: usize, raw: &str, files: &BTreeMap<String, (usize, String)>) -> Finding {
    let others = files
        .keys()
        .filter(|other| other.as_str() != path)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    Finding::code(
        path,
        line,
        CHECK_ID,
        Severity::Warning,
        format!("environment variable '{raw}' is also read in {others}; consolidate env settings"),
    )
}

fn rust_settings_findings(facts: &RustFactsMap, roots: &Roots, checked: &Checked) -> Vec<Finding> {
    let mut by_key: BTreeMap<(String, String), BTreeMap<String, (usize, String)>> = BTreeMap::new();
    for (path, info) in facts {
        for (key, entry) in &info.settings.env_keys {
            by_key
                .entry((roots[path].clone(), key.clone()))
                .or_default()
                .insert(path.clone(), entry.clone());
        }
    }
    by_key
        .values()
        .filter(|files| files.len() > 1)
        .flat_map(|files| {
            files
                .iter()
                .filter(|(path, _)| checked.contains(*path))
                .map(|(path, (line, raw))| rust_setting_finding(path, *line, raw, files))
        })
        .collect()
}

fn sort_findings(findings: &mut [Finding]) {
    findings.sort_by(|left, right| {
        (&left.path, left.line, &left.check_id, &left.message).cmp(&(
            &right.path,
            right.line,
            &right.check_id,
            &right.message,
        ))
    });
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
    let rust = collect_rust_facts(&graph.sources, outcomes);
    let roots = manifest_roots(&facts, current);
    let (registered, barrels) = registered_modules(&facts, &all_barrels, &graph.edges);
    let mounted = mount_prefixes(&facts, &graph.edges, &barrels);
    let (duplicate_routes, mut backend_paths) = route_findings(&facts, &mounted, &roots, &checked);
    backend_paths.extend(rust_backend_paths(&rust));
    let mut findings = unregistered_routers(&facts, &registered, &roots, &checked);
    findings.extend(duplicate_settings(&facts, &roots, &checked));
    findings.extend(rust_settings_findings(&rust, &rust_roots(&rust, current), &checked));
    findings.extend(duplicate_routes);
    findings.extend(script_findings(&graph, &checked, &backend_paths));
    sort_findings(&mut findings);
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
