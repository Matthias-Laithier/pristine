use std::collections::HashMap;

use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck, PathCheck, PathCheckContext};
use crate::imports::cycles::{DependencyGraph, ImportCycle, cyclic_components, dependency_graph, shortest_cycle};
use crate::imports::edges::ImportEdge;
use crate::imports::repository::graph::{graph_suffixes, repository_import_graph_arc};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{ParsedFile, line_of, named_children};

const CYCLES_ID: &str = "DEP-3";
const EXPORTS_ID: &str = "DEP-4";
const CYCLE_FIXES: &str = "move the shared contract into a lower-level module that depends on neither side, invert one dependency through a contract wired at the composition root, or merge modules that cannot be separated";

pub const CYCLE_CHECK: PathCheck = PathCheck {
    check_id: CYCLES_ID,
    title: "Import Cycles",
    summary: concat!(
        "Import cycles between files. Python imports, including lazy, dynamic with literal names, and TYPE_CHECKING ones, and relative TS and JS imports, including type-only ones, that resolve with certainty to a file of the repository. ",
        "Cycles are reported when they pass through a checked file."
    ),
    run: run_import_cycles,
};

pub const EXPORT_CHECK: FileCheck = FileCheck {
    check_id: EXPORTS_ID,
    title: "Export Contracts",
    summary: "JS/TS: export * from a relative module in an index file. Tests are exempt.",
    languages: CheckLanguages::ScriptOnly,
    run: check_export_contract,
};

pub(crate) fn cycle_finding(cycle: &ImportCycle, line: usize) -> Finding {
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

pub(crate) fn has_graph_file(paths: &[String]) -> bool {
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

pub(crate) fn detect_import_cycles(checked_paths: &[String], graph_paths: &[String]) -> Vec<Finding> {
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

fn star_export(statement: Node<'_>) -> bool {
    let mut cursor = statement.walk();
    let token_kinds: Vec<_> = statement.children(&mut cursor).map(|child| child.kind()).collect();
    token_kinds.contains(&"*")
        && !token_kinds
            .iter()
            .any(|kind| matches!(*kind, "export_clause" | "namespace_export"))
}

fn relative_source<'a>(parsed: &'a ParsedFile, statement: Node<'_>) -> Option<&'a str> {
    let source = parsed.text_of(statement.child_by_field_name("source")).unwrap_or("");
    source
        .trim_matches(|character| matches!(character, '\'' | '"'))
        .starts_with('.')
        .then_some(source)
}

fn script_findings(parsed: &ParsedFile) -> Vec<Finding> {
    named_children(parsed.root())
        .into_iter()
        .filter(|statement| statement.kind() == "export_statement")
        .filter(|statement| star_export(*statement))
        .filter_map(|statement| relative_source(parsed, statement).map(|source| (statement, source)))
        .map(|(statement, source)| {
            Finding::code(
                parsed.path.clone(),
                line_of(statement),
                EXPORTS_ID,
                Severity::Warning,
                format!("index re-exports every name of {source}; export the public names explicitly"),
            )
        })
        .collect()
}

fn index_path(path: &str) -> bool {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    name.rsplit_once('.')
        .filter(|(stem, _)| !stem.is_empty())
        .map_or(name, |(stem, _)| stem)
        == "index"
}

pub fn check_export_contract(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.language.is_script() || !index_path(&parsed.path) || parsed.is_test {
        return Vec::new();
    }
    script_findings(parsed)
}
