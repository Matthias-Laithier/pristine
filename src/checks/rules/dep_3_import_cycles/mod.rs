#[cfg(test)]
mod tests;

use std::collections::HashMap;

use rustc_hash::FxHashSet;

use crate::checks::definitions::{Fact, FindingScope, PathCheck, PathCheckContext, SOURCE_LANGUAGES};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::imports::cycles::{DependencyGraph, ImportCycle, cyclic_components, dependency_graph, shortest_cycle};
use crate::imports::edges::ImportEdge;
use crate::imports::repository::graph::{graph_suffixes, repository_import_graph_arc};
use crate::reports::findings::{Finding, Severity};

const CYCLES_ID: &str = "DEP-3";
const CYCLE_FIXES: &str = "move the shared contract into a lower-level module that depends on neither side, invert one dependency through a contract wired at the composition root, or merge modules that cannot be separated";

pub const CHECK: PathCheck = PathCheck {
    languages: SOURCE_LANGUAGES,
    check_id: CYCLES_ID,
    anchor: FindingScope::FileWithLine,
    facts: &[Fact::Graph],
    title: "Import Cycles",
    summary: concat!(
        "Import cycles between files. Python imports (including lazy, dynamic with literal names, and TYPE_CHECKING ones), ",
        "relative TS and JS imports (including type-only ones), and Rust crate-internal use imports that resolve with certainty to a file of the repository. ",
        "Cycles are reported when they pass through a checked file."
    ),
    run: run_import_cycles,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::path(
    "src/cycle/a.rs",
    &[
        ("src/lib.rs", "pub mod cycle;\n"),
        ("src/cycle/mod.rs", "pub mod a;\npub mod b;\n"),
        (
            "src/cycle/a.rs",
            "use crate::cycle::b::second;\npub fn first(v: u64) -> u64 { second(v) }\n",
        ),
        (
            "src/cycle/b.rs",
            "use crate::cycle::a::first;\npub fn second(v: u64) -> u64 { first(v) }\n",
        ),
    ],
));

fn cycle_finding(cycle: &ImportCycle, line: usize) -> Finding {
    let description = if cycle.component_size != cycle.path.len().saturating_sub(1) {
        format!(
            "{}, one of the cycles among {} mutually dependent files",
            cycle.path.join(" -> "),
            cycle.component_size
        )
    } else {
        cycle.path.join(" -> ")
    };
    Finding::code(
        cycle.path[0].clone(),
        line,
        CYCLES_ID,
        Severity::Error,
        format!("import cycle {description}; {CYCLE_FIXES}"),
    )
}

fn has_graph_file(paths: &[String]) -> bool {
    let suffixes = graph_suffixes();
    paths.iter().any(|path| {
        let Some(dot) = path.rfind('.') else {
            return false;
        };
        let slash = path.rfind('/');
        slash.map_or(0, |slash| slash + 1) < dot && suffixes.contains(&&path[dot..])
    })
}

fn edge_lines(edges: &[ImportEdge]) -> HashMap<(String, String), usize> {
    edges.iter().fold(HashMap::new(), |mut lines, edge| {
        lines
            .entry((edge.source.clone(), edge.target.clone()))
            .and_modify(|current| *current = (*current).min(edge.line))
            .or_insert(edge.line);
        lines
    })
}

fn cycles(graph: &DependencyGraph, checked: &FxHashSet<String>) -> Vec<ImportCycle> {
    let mut found: Vec<_> = cyclic_components(graph)
        .iter()
        .filter_map(|component| {
            let start = component
                .iter()
                .filter(|member| checked.contains(*member))
                .min()?
                .clone();
            Some(ImportCycle {
                path: shortest_cycle(graph, component, &start),
                component_size: component.len(),
            })
        })
        .filter(|cycle| cycle.path.len() > 1)
        .collect();
    found.sort_by(|left, right| left.path[0].cmp(&right.path[0]));
    found
}

fn detect_import_cycles(checked_paths: &[String], graph_paths: &[String]) -> Vec<Finding> {
    if !has_graph_file(graph_paths) {
        return Vec::new();
    }
    let graph = repository_import_graph_arc(graph_paths);
    let dependency_graph = dependency_graph(&graph.edges);
    let checked: FxHashSet<String> = checked_paths.iter().cloned().collect();
    let cycles = cycles(&dependency_graph, &checked);
    if cycles.is_empty() {
        return Vec::new();
    }
    let lines = edge_lines(&graph.edges);
    cycles
        .iter()
        .filter_map(|cycle| {
            let pair = (cycle.path[0].clone(), cycle.path[1].clone());
            lines.get(&pair).map(|line| cycle_finding(cycle, *line))
        })
        .collect()
}

fn run_import_cycles(context: &PathCheckContext<'_>) -> Vec<Finding> {
    detect_import_cycles(context.files, context.graph_files.unwrap_or(context.files))
}
