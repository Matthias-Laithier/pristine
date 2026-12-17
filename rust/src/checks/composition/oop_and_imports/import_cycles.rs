use std::collections::HashMap;

use rustc_hash::FxHashSet;

use crate::checks::definitions::{PathCheck, PathCheckContext};
use crate::imports::cycles::{DependencyGraph, ImportCycle, cyclic_components, shortest_cycle};
use crate::imports::edges::ImportEdge;
use crate::imports::repository::graph::{graph_suffixes, repository_import_graph};
use crate::reports::findings::{Finding, Severity};

const CHECK_ID: &str = "DEP-3";
const CYCLE_FIXES: &str = "move the shared contract into a lower-level module that depends on neither side, invert one dependency through a contract wired at the composition root, or merge modules that cannot be separated";

fn cycle_finding(cycle: &ImportCycle, line: usize) -> Finding {
    let mut description = cycle.path.join(" -> ");
    if cycle.component_size != cycle.path.len().saturating_sub(1) {
        description = format!(
            "{description}, one of the cycles among {} mutually dependent files",
            cycle.component_size
        );
    }
    Finding::code(
        cycle.path[0].clone(),
        line,
        CHECK_ID,
        Severity::Error,
        format!("import cycle {description}; {CYCLE_FIXES}"),
    )
}

fn has_graph_file(paths: &[String]) -> bool {
    let suffixes = graph_suffixes();
    paths.iter().any(|path| {
        let dot = path.rfind('.');
        let slash = path.rfind('/');
        dot.is_some_and(|dot| {
            dot as isize > slash.map_or(0, |slash| slash as isize + 1) && suffixes.contains(&&path[dot..])
        })
    })
}

fn component_cycle(component: &FxHashSet<String>, graph: &DependencyGraph, start: &str) -> ImportCycle {
    let mut sub = DependencyGraph::default();
    for member in component {
        let mut targets: Vec<String> = graph
            .get(member)
            .into_iter()
            .flatten()
            .filter(|target| component.contains(*target))
            .cloned()
            .collect();
        targets.sort();
        targets.dedup();
        sub.insert(member.clone(), targets);
    }
    ImportCycle {
        path: shortest_cycle(&sub, component, start),
        component_size: component.len(),
    }
}

fn first_edge_lines(edges: &[ImportEdge], needed: &FxHashSet<(String, String)>) -> HashMap<(String, String), usize> {
    let mut lines: HashMap<(String, String), usize> = HashMap::new();
    for edge in edges {
        let pair = (edge.source.clone(), edge.target.clone());
        if needed.contains(&pair) {
            lines
                .entry(pair)
                .and_modify(|line| *line = (*line).min(edge.line))
                .or_insert(edge.line);
        }
    }
    lines
}

fn detect_import_cycles(checked_paths: &[String], graph_paths: &[String]) -> Vec<Finding> {
    if !has_graph_file(graph_paths) {
        return Vec::new();
    }
    let graph = repository_import_graph(graph_paths);
    let dependency_graph = crate::imports::cycles::dependency_graph(&graph.edges);
    let checked: FxHashSet<String> = checked_paths.iter().cloned().collect();
    let mut cycles: Vec<_> = cyclic_components(&dependency_graph)
        .iter()
        .filter_map(|component| {
            let start = component
                .iter()
                .filter(|member| checked.contains(*member))
                .min()?
                .clone();
            Some(component_cycle(component, &dependency_graph, &start))
        })
        .filter(|cycle| cycle.path.len() > 1)
        .collect();
    if cycles.is_empty() {
        return Vec::new();
    }
    cycles.sort_by(|left, right| left.path[0].cmp(&right.path[0]));
    let needed = cycles
        .iter()
        .map(|cycle| (cycle.path[0].clone(), cycle.path[1].clone()))
        .collect();
    let lines = first_edge_lines(&graph.edges, &needed);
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

pub const CHECK: PathCheck = PathCheck {
    check_id: CHECK_ID,
    title: "Import Cycles",
    summary: "Import cycles between files. Python imports, including lazy, dynamic with literal names, and TYPE_CHECKING ones, and relative TS and JS imports, including type-only ones, that resolve with certainty to a file of the repository. Cycles are reported when they pass through a checked file.",
    run: run_import_cycles,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::composition::oop_and_imports::test_support::{TempDir, commit_all, init_repo, with_current_dir};

    #[test]
    fn reports_cycle_with_first_import_line_and_component_size() {
        let cycle = ImportCycle {
            path: vec!["cart.py".to_string(), "price.py".to_string(), "cart.py".to_string()],
            component_size: 3,
        };
        let finding = cycle_finding(&cycle, 1);
        assert_eq!(finding.path, "cart.py");
        assert_eq!(finding.line, 1);
        assert_eq!(finding.severity, Severity::Error);
        assert_eq!(
            finding.message,
            "import cycle cart.py -> price.py -> cart.py, one of the cycles among 3 mutually dependent files; move the shared contract into a lower-level module that depends on neither side, invert one dependency through a contract wired at the composition root, or merge modules that cannot be separated"
        );
    }

    #[test]
    fn detects_python_cycle_from_repository_graph() {
        let temp = TempDir::new("dep3-cycle");
        init_repo(temp.path());
        temp.write("orders.py", "import invoices\n");
        temp.write("invoices.py", "def total():\n    from orders import save\n");
        commit_all(temp.path(), "fixture");
        let paths = vec!["orders.py".to_string(), "invoices.py".to_string()];
        let found = with_current_dir(temp.path(), || detect_import_cycles(&paths, &paths));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].path, "invoices.py");
        assert_eq!(found[0].line, 2);
        assert!(
            found[0]
                .message
                .starts_with("import cycle invoices.py -> orders.py -> invoices.py;")
        );
    }

    #[test]
    fn ignores_paths_without_graph_sources() {
        assert!(!has_graph_file(&["README.md".to_string()]));
        assert!(has_graph_file(&["src/orders.py".to_string()]));
        assert!(detect_import_cycles(&["README.md".to_string()], &["README.md".to_string()]).is_empty());
    }
}
