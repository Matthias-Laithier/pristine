use self::layers::layer_findings;
use self::rules::{boundary_findings, forbidden_import_findings, isolated_findings, ownership_findings};
use self::shared::{CHECK_ID, RelPaths};
use crate::checks::definitions::{Fact, FindingScope, PathCheck, PathCheckContext, SOURCE_LANGUAGES};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::contract::{RepoContract, contract_relative, load_contract};
use crate::files::paths::exists;
use crate::imports::edges::ImportEdge;
use crate::imports::repository::graph::repository_import_graph_arc;
use crate::imports::repository::session::ImportGraph;
use crate::reports::findings::{Finding, Severity};
use rustc_hash::FxHashSet;
use std::borrow::Cow;
use std::path::Path;
#[cfg(test)]
mod contract_tests;
mod layers;
mod ownership_calls;
mod ownership_imports;
#[cfg(test)]
mod rule_tests;
mod rules;
mod shared;

pub const CHECK: PathCheck = PathCheck {
    languages: SOURCE_LANGUAGES,
    check_id: CHECK_ID,
    anchor: FindingScope::FileWithLine,
    facts: &[Fact::Graph],
    title: "Repository Architecture Contract",
    summary: "Enforces optional pristine.toml or [tool.pristine] layers (direct and transitive one-way top-down flow), cross-boundary import restrictions, isolated sibling feature directories, forbidden module imports, and declarative ownership rules.",
    run: check_contract_boundaries,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::path(
    "src/domain/model.rs",
    &[
        ("pristine.toml", "layers = [\"api\", \"domain\"]\n"),
        ("src/lib.rs", "pub mod api;\npub mod domain;\n"),
        ("src/api/mod.rs", "pub mod handler;\n"),
        ("src/api/handler.rs", "pub fn serve() -> u64 { 1 }\n"),
        ("src/domain/mod.rs", "pub mod model;\n"),
        (
            "src/domain/model.rs",
            "use crate::api::handler::serve;\npub fn build() -> u64 { serve() }\n",
        ),
    ],
));
fn load_for_paths(paths: &[String]) -> (Option<RepoContract>, Option<Finding>) {
    let anchor = paths
        .iter()
        .find(|path| exists(path.as_str()))
        .map_or(Path::new("."), |path| Path::new(path.as_str()))
        .to_path_buf();
    match load_contract(Some(&anchor)) {
        Ok(contract) => (Some(contract), None),
        Err(error) => (
            None,
            Some(Finding::verification(
                error.path,
                1,
                CHECK_ID,
                Severity::Error,
                error.message,
            )),
        ),
    }
}
fn relative_paths(graph: &ImportGraph, checked: &FxHashSet<String>, root_dir: Option<&str>) -> RelPaths {
    graph
        .sources
        .keys()
        .chain(checked.iter())
        .chain(
            graph
                .edges
                .iter()
                .chain(&graph.rust_mod_edges)
                .flat_map(|edge| [&edge.source, &edge.target]),
        )
        .map(|path| (path.clone(), contract_relative(path, root_dir)))
        .collect()
}
fn edge_findings(
    edges: &[ImportEdge],
    contract: &RepoContract,
    rel_paths: &RelPaths,
    checked: &FxHashSet<String>,
) -> Vec<Finding> {
    let mut findings = layer_findings(edges, checked, &contract.layers, rel_paths);
    findings.extend(boundary_findings(edges, checked, &contract.boundaries, rel_paths));
    findings.extend(isolated_findings(edges, checked, &contract.isolated, rel_paths));
    findings
}
fn source_findings(
    graph: &ImportGraph,
    contract: &RepoContract,
    checked: &FxHashSet<String>,
    rel_paths: &RelPaths,
) -> Vec<Finding> {
    let mut findings = forbidden_import_findings(&graph.sources, checked, &contract.forbidden_imports, rel_paths);
    findings.extend(ownership_findings(
        &graph.sources,
        checked,
        &contract.ownership,
        rel_paths,
    ));
    findings
}
pub fn check_contract_boundaries(ctx: &PathCheckContext) -> Vec<Finding> {
    let paths = ctx.files;
    let (contract, error_finding) = load_for_paths(paths);
    if let Some(finding) = error_finding {
        return vec![finding];
    }
    let Some(contract) = contract.filter(|contract| contract.has_architecture_rules()) else {
        return Vec::new();
    };
    let checked: FxHashSet<String> = paths.iter().cloned().collect();
    let graph = repository_import_graph_arc(paths);
    let rel_paths = relative_paths(&graph, &checked, contract.root_dir.as_deref());
    let mut findings = if contract.layers.is_empty() && contract.boundaries.is_empty() && contract.isolated.is_empty() {
        Vec::new()
    } else {
        let edges: Cow<'_, [ImportEdge]> = if graph.rust_mod_edges.is_empty() {
            Cow::Borrowed(&graph.edges)
        } else {
            Cow::Owned(graph.edges.iter().chain(&graph.rust_mod_edges).cloned().collect())
        };
        edge_findings(&edges, &contract, &rel_paths, &checked)
    };
    findings.extend(source_findings(&graph, &contract, &checked, &rel_paths));
    findings
}
