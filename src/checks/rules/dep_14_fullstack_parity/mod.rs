mod fetch;
mod mounts;
mod python_facts;
mod routes;
#[cfg(test)]
mod rust_mount_tests;
mod rust_settings;
#[cfg(test)]
mod rust_tests;
#[cfg(test)]
mod tests;

use crate::checks::composition::architecture_b::common::absolute_path;
use crate::checks::composition::architecture_b::rust_backend::rust_route_findings;
use crate::checks::definitions::{Fact, FindingScope, PathCheck, PathCheckContext, SOURCE_LANGUAGES};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::imports::edges::cwd_realpath;
use crate::imports::repository::graph::build_import_graph_arc_at;
use crate::imports::repository::roots::{RootCaches, nearest_manifest_root_with};
use crate::reports::findings::Finding;
use fetch::{is_script, script_findings};
use mounts::{CHECK_ID, Checked, Facts, Outcomes, Roots, is_skipped, mount_prefixes, registered_modules};
use python_facts::collect_python_facts;
use routes::{duplicate_settings, route_findings, unregistered_routers};
use rust_settings::{collect_rust_facts, rust_backend_paths, rust_roots, rust_settings_findings};

pub const CHECK: PathCheck = PathCheck {
    languages: SOURCE_LANGUAGES,
    check_id: CHECK_ID,
    anchor: FindingScope::FileWithLine,
    facts: &[Fact::Graph, Fact::RustBackend],
    title: "Full-Stack API and Settings Parity",
    summary: concat!(
        "Unregistered FastAPI APIRouters, duplicate FastAPI routes, duplicate Rust routes proven on the same router (Axum/Actix/Rocket), ",
        "mismatched /api/ frontend fetches against FastAPI or Rust backend routes, and duplicate BaseSettings or Rust env::var keys. ",
        "Fetch comparisons are skipped when a Rust mount prefix cannot be resolved."
    ),
    run,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::path(
    "src/routes.rs",
    &[
        ("src/lib.rs", "pub mod routes;\n"),
        (
            "src/routes.rs",
            concat!(
                "use axum::{Router, routing::get};\n",
                "fn list_a() -> &'static str { \"a\" }\n",
                "fn list_b() -> &'static str { \"b\" }\n",
                "pub fn app() -> Router {\n",
                "    Router::new()\n",
                "        .route(\"/api/v1/items\", get(list_a))\n",
                "        .route(\"/api/v1/items\", get(list_b))\n",
                "}\n",
            ),
        ),
    ],
));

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
    let mut caches = RootCaches::default();
    facts
        .keys()
        .map(|path| {
            let root =
                nearest_manifest_root_with(&absolute_path(current, path), &["pyproject.toml"], Some(&mut caches));
            (path.clone(), root)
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

fn collect_backend_findings(
    graph: &crate::imports::repository::session::ImportGraph,
    facts: &Facts,
    rust: &mounts::RustFactsMap,
    checked: &Checked,
    current: &str,
    outcomes: &Outcomes,
) -> Vec<Finding> {
    let roots = manifest_roots(facts, current);
    let (registered, barrels) = registered_modules(facts, &graph.sources, &graph.edges, outcomes);
    let mounted = if facts.is_empty() {
        Default::default()
    } else {
        mount_prefixes(facts, &graph.edges, &barrels)
    };
    let (duplicate_routes, mut backend_paths) = route_findings(facts, &mounted, &roots, checked);
    let has_python_routes = !backend_paths.is_empty();
    let has_unresolved_rust_mount = rust.values().any(|info| info.has_unresolved_mount);
    backend_paths.extend(rust_backend_paths(rust));
    let mut findings = unregistered_routers(facts, &registered, &roots, checked);
    findings.extend(duplicate_settings(facts, &roots, checked));
    findings.extend(rust_settings_findings(rust, &rust_roots(rust, current), checked));
    findings.extend(duplicate_routes);
    findings.extend(rust_route_findings(rust, checked));
    if !has_unresolved_rust_mount {
        findings.extend(script_findings(graph, checked, &backend_paths, has_python_routes));
    }
    findings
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
    let (facts, rust) = rayon::join(
        || collect_python_facts(&graph.sources, outcomes),
        || collect_rust_facts(&graph.sources, outcomes),
    );
    let mut findings = collect_backend_findings(&graph, &facts, &rust, &checked, current, outcomes);
    sort_findings(&mut findings);
    findings
}

pub(crate) fn run(ctx: &PathCheckContext<'_>) -> Vec<Finding> {
    run_at_with_outcomes(
        ctx.graph_files.unwrap_or(ctx.files),
        ctx.files,
        &cwd_realpath(),
        ctx.outcomes,
    )
}

#[cfg(test)]
pub(crate) fn run_at(paths: &[String], checked_paths: &[String], current: &str) -> Vec<Finding> {
    run_at_with_outcomes(paths, checked_paths, current, &Default::default())
}
