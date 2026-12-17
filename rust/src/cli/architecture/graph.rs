use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use crate::contract::{Contract, ContractError, cwd_exclude_patterns, load_contract};

use super::paths::{is_test_path, posix_parent, posix_parts};

pub use super::{EXIT_CLEAN, EXIT_THRESHOLD_EXCEEDED, EXIT_UNRESOLVED, EXIT_USAGE};

pub type DependencyGraph = BTreeMap<String, Vec<String>>;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ImportEdge {
    pub source: String,
    pub target: String,
    pub line: usize,
}

impl ImportEdge {
    pub fn new(source: impl Into<String>, target: impl Into<String>, line: usize) -> Self {
        Self {
            source: source.into(),
            target: target.into(),
            line,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportGraph {
    pub sources: BTreeSet<String>,
    pub edges: Vec<ImportEdge>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScopedGraph {
    pub prod_files: Vec<String>,
    pub test_files: Vec<String>,
    pub prod_edges: Vec<ImportEdge>,
}

pub trait ArchitectureBackend {
    fn discover_files(&self, paths: &[PathBuf], excludes: &[String]) -> Vec<String>;

    fn import_graph(&self, paths: &[String]) -> ImportGraph;

    fn discover_changed_files(
        &self,
        paths: &[PathBuf],
        excludes: &[String],
        diff: Option<&str>,
    ) -> Option<Vec<String>> {
        let _ = (paths, excludes, diff);
        None
    }

    fn workspace_root(&self, paths: &[PathBuf]) -> PathBuf {
        workspace_root(paths)
    }
}

fn path_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn absolute_lexical(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        env::current_dir().unwrap_or_else(|_| PathBuf::from(".")).join(path)
    };
    let mut cleaned = PathBuf::new();
    for component in absolute.components() {
        use std::path::Component;
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                cleaned.pop();
            }
            other => cleaned.push(other.as_os_str()),
        }
    }
    cleaned
}

pub(crate) fn realpath(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| absolute_lexical(path))
}

fn relative_to(resolved: &str, current: &str) -> String {
    if resolved == current {
        return ".".to_string();
    }
    let prefix = format!("{}/", current.trim_end_matches('/'));
    resolved.strip_prefix(&prefix).unwrap_or(resolved).to_string()
}

fn repository_root(directory: &Path) -> Option<PathBuf> {
    let resolved = realpath(directory);
    let anchor = if resolved.is_dir() {
        resolved
    } else {
        resolved.parent()?.to_path_buf()
    };
    anchor
        .ancestors()
        .find(|folder| folder.join(".git").exists())
        .map(Path::to_path_buf)
}

pub fn load_safe_contract(anchor: &Path) -> Result<Contract, ContractError> {
    load_contract(Some(anchor))
}

pub fn contract_exclude_patterns(contract: Option<&Contract>) -> Vec<String> {
    contract.map_or_else(Vec::new, |contract| {
        cwd_exclude_patterns(&contract.exclude, contract.root_dir.as_deref())
    })
}

pub fn scope_relative(path: &str, root: &str) -> String {
    relative_to(&path_text(&realpath(Path::new(path))), root)
}

pub fn is_ancestor_dir(first: &str, second: &str) -> bool {
    let first_parts = posix_parts(first);
    let second_parts = posix_parts(second);
    first_parts.len() < second_parts.len() && second_parts.starts_with(&first_parts)
}

pub fn directory_graph(prod_files: &[String], prod_edges: &[ImportEdge]) -> DependencyGraph {
    let parent_of: BTreeMap<&str, String> = prod_files
        .iter()
        .map(|path| (path.as_str(), posix_parent(path)))
        .collect();
    let mut targets: BTreeMap<String, BTreeSet<String>> = parent_of
        .values()
        .map(|directory| (directory.clone(), BTreeSet::new()))
        .collect();
    let mut seen_pairs = BTreeSet::new();
    for edge in prod_edges {
        let source_dir = parent_of
            .get(edge.source.as_str())
            .cloned()
            .unwrap_or_else(|| posix_parent(&edge.source));
        let target_dir = parent_of
            .get(edge.target.as_str())
            .cloned()
            .unwrap_or_else(|| posix_parent(&edge.target));
        let pair = (source_dir.clone(), target_dir.clone());
        if source_dir == target_dir || !seen_pairs.insert(pair) {
            continue;
        }
        if is_ancestor_dir(&source_dir, &target_dir) || is_ancestor_dir(&target_dir, &source_dir) {
            continue;
        }
        targets.entry(source_dir).or_default().insert(target_dir.clone());
        targets.entry(target_dir).or_default();
    }
    targets
        .into_iter()
        .map(|(directory, children)| (directory, children.into_iter().collect()))
        .collect()
}

fn graph_nodes(graph: &DependencyGraph) -> BTreeSet<String> {
    graph.keys().cloned().chain(graph.values().flatten().cloned()).collect()
}

fn strongly_connected_components(graph: &DependencyGraph) -> Vec<Vec<String>> {
    let nodes = graph_nodes(graph);
    let mut visited = BTreeSet::new();
    let mut finish_order = Vec::with_capacity(nodes.len());
    for start in &nodes {
        if visited.contains(start) {
            continue;
        }
        let mut stack = vec![(start.clone(), false)];
        while let Some((node, leaving)) = stack.pop() {
            if leaving {
                finish_order.push(node);
                continue;
            }
            if !visited.insert(node.clone()) {
                continue;
            }
            stack.push((node.clone(), true));
            if let Some(children) = graph.get(&node) {
                for child in children.iter().rev() {
                    if !visited.contains(child) {
                        stack.push((child.clone(), false));
                    }
                }
            }
        }
    }

    let mut reverse: BTreeMap<String, Vec<String>> = nodes.iter().map(|node| (node.clone(), Vec::new())).collect();
    for (source, targets) in graph {
        for target in targets {
            reverse.entry(target.clone()).or_default().push(source.clone());
        }
    }
    let mut assigned = BTreeSet::new();
    let mut components = Vec::new();
    for start in finish_order.iter().rev() {
        if assigned.contains(start) {
            continue;
        }
        let mut component = Vec::new();
        let mut stack = vec![start.clone()];
        while let Some(node) = stack.pop() {
            if !assigned.insert(node.clone()) {
                continue;
            }
            component.push(node.clone());
            if let Some(parents) = reverse.get(&node) {
                stack.extend(parents.iter().cloned());
            }
        }
        component.sort();
        components.push(component);
    }
    components
}

pub(crate) fn cyclic_components(graph: &DependencyGraph) -> Vec<Vec<String>> {
    let mut cycles: Vec<Vec<String>> = strongly_connected_components(graph)
        .into_iter()
        .filter(|component| component.len() > 1)
        .collect();
    cycles.sort_by(|first, second| first[0].cmp(&second[0]));
    cycles
}

fn scc_mapping(graph: &DependencyGraph) -> (BTreeMap<String, String>, Vec<Vec<String>>) {
    let cycles = cyclic_components(graph);
    let mut scc_of: BTreeMap<String, String> = graph_nodes(graph)
        .into_iter()
        .map(|node| (node.clone(), node))
        .collect();
    for cycle in &cycles {
        let representative = cycle[0].clone();
        for node in cycle {
            scc_of.insert(node.clone(), representative.clone());
        }
    }
    (scc_of, cycles)
}

pub fn condensed_layers(graph: &DependencyGraph) -> (Vec<Vec<String>>, Vec<Vec<String>>) {
    if graph.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let (scc_of, cycles) = scc_mapping(graph);
    let mut edges_by_scc: BTreeMap<String, BTreeSet<String>> =
        scc_of.values().map(|scc| (scc.clone(), BTreeSet::new())).collect();
    for (source, targets) in graph {
        let source_scc = &scc_of[source];
        for target in targets {
            let target_scc = &scc_of[target];
            if source_scc != target_scc {
                edges_by_scc
                    .entry(source_scc.clone())
                    .or_default()
                    .insert(target_scc.clone());
            }
        }
    }
    let dag: DependencyGraph = edges_by_scc
        .into_iter()
        .map(|(scc, children)| (scc, children.into_iter().collect()))
        .collect();
    let mut remaining: BTreeMap<String, usize> = dag.keys().map(|node| (node.clone(), 0)).collect();
    for children in dag.values() {
        for child in children {
            *remaining.entry(child.clone()).or_default() += 1;
        }
    }
    let mut depths: BTreeMap<String, usize> = dag.keys().map(|node| (node.clone(), 0)).collect();
    let mut queue: VecDeque<String> = dag.keys().filter(|node| remaining[*node] == 0).cloned().collect();
    while let Some(node) = queue.pop_front() {
        let next_depth = depths[&node] + 1;
        for child in &dag[&node] {
            let depth = depths.entry(child.clone()).or_default();
            *depth = (*depth).max(next_depth);
            let remaining_child = remaining.entry(child.clone()).or_default();
            *remaining_child -= 1;
            if *remaining_child == 0 {
                queue.push_back(child.clone());
            }
        }
    }
    let mut by_depth: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    for directory in graph.keys() {
        let depth = depths[&scc_of[directory]];
        by_depth.entry(depth).or_default().push(directory.clone());
    }
    (by_depth.into_values().collect(), cycles)
}

pub fn reverse_adjacency(edges: &[ImportEdge]) -> BTreeMap<String, BTreeSet<String>> {
    let mut reverse: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for edge in edges {
        if edge.source != edge.target {
            reverse
                .entry(edge.target.clone())
                .or_default()
                .insert(edge.source.clone());
        }
    }
    reverse
}

pub fn reverse_closure(touched: &[String], reverse: &BTreeMap<String, BTreeSet<String>>) -> BTreeSet<String> {
    let mut visited: BTreeSet<String> = touched.iter().cloned().collect();
    let mut queue: VecDeque<String> = touched.iter().cloned().collect();
    while let Some(current) = queue.pop_front() {
        if let Some(importers) = reverse.get(&current) {
            for importer in importers {
                if visited.insert(importer.clone()) {
                    queue.push_back(importer.clone());
                }
            }
        }
    }
    visited
}

pub fn scoped_graph(target: &Path, excludes: &[String], backend: &dyn ArchitectureBackend) -> ScopedGraph {
    let discovered = backend.discover_files(&[target.to_path_buf()], excludes);
    if discovered.is_empty() {
        return ScopedGraph::default();
    }
    let graph = backend.import_graph(&discovered);
    let scope: BTreeSet<String> = discovered.into_iter().collect();
    let target_root = path_text(&realpath(target));
    let rel_map: BTreeMap<String, String> = graph
        .sources
        .iter()
        .filter(|path| scope.contains(*path))
        .map(|path| (path.clone(), scope_relative(path, &target_root)))
        .collect();
    let mut prod_files = Vec::new();
    let mut test_files = Vec::new();
    for relative in rel_map.values() {
        if is_test_path(relative) {
            test_files.push(relative.clone());
        } else {
            prod_files.push(relative.clone());
        }
    }
    prod_files.sort();
    test_files.sort();
    let prod_set: BTreeSet<&str> = prod_files.iter().map(String::as_str).collect();
    let prod_edges = graph
        .edges
        .iter()
        .filter_map(|edge| {
            let source = rel_map.get(&edge.source)?;
            let target = rel_map.get(&edge.target)?;
            (source != target && prod_set.contains(source.as_str()) && prod_set.contains(target.as_str()))
                .then(|| ImportEdge::new(source, target, edge.line))
        })
        .collect();
    ScopedGraph {
        prod_files,
        test_files,
        prod_edges,
    }
}

pub fn workspace_root(paths: &[PathBuf]) -> PathBuf {
    let anchor = paths
        .iter()
        .find(|path| path.exists())
        .map(|path| {
            if path.is_dir() {
                path.clone()
            } else {
                path.parent().unwrap_or(Path::new(".")).to_path_buf()
            }
        })
        .unwrap_or_else(|| PathBuf::from("."));
    let resolved = realpath(&anchor);
    if let Some(root) = repository_root(&resolved) {
        return root;
    }
    let cwd = realpath(&env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    if resolved == cwd || resolved.starts_with(&cwd) {
        PathBuf::from(".")
    } else {
        anchor
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_string()).collect()
    }

    fn edge(source: &str, target: &str) -> ImportEdge {
        ImportEdge::new(source, target, 1)
    }

    fn sample_graph() -> (Vec<String>, Vec<ImportEdge>) {
        (
            strings(&[
                "api/routes.py",
                "services/user.py",
                "domain/model.py",
                "alpha/one.py",
                "beta/two.py",
            ]),
            vec![
                edge("api/routes.py", "services/user.py"),
                edge("api/routes.py", "domain/model.py"),
                edge("services/user.py", "domain/model.py"),
                edge("alpha/one.py", "beta/two.py"),
                edge("beta/two.py", "alpha/one.py"),
            ],
        )
    }

    #[test]
    fn directory_graph_skips_self_and_ancestor_edges() {
        let files = strings(&["a/one.py", "a/b/two.py", "c/three.py"]);
        let edges = vec![
            edge("a/one.py", "a/b/two.py"),
            edge("a/one.py", "a/one.py"),
            edge("c/three.py", "a/one.py"),
            edge("c/three.py", "a/one.py"),
        ];
        let graph = directory_graph(&files, &edges);
        assert_eq!(graph["a"], Vec::<String>::new());
        assert_eq!(graph["a/b"], Vec::<String>::new());
        assert_eq!(graph["c"], strings(&["a"]));
    }

    #[test]
    fn condenses_cycles_and_computes_topological_layers() {
        let (files, edges) = sample_graph();
        let graph = directory_graph(&files, &edges);
        let (layers, cycles) = condensed_layers(&graph);
        assert_eq!(
            layers,
            vec![
                strings(&["alpha", "api", "beta"]),
                strings(&["services"]),
                strings(&["domain"])
            ]
        );
        assert_eq!(cycles, vec![strings(&["alpha", "beta"])]);
        assert_eq!(condensed_layers(&DependencyGraph::new()), (Vec::new(), Vec::new()));
    }

    #[test]
    fn reverse_closure_ignores_self_edges_and_includes_all_importers() {
        let edges = vec![
            edge("api.py", "service.py"),
            edge("service.py", "core.py"),
            edge("core.py", "core.py"),
            edge("test_api.py", "api.py"),
        ];
        let reverse = reverse_adjacency(&edges);
        let closure = reverse_closure(&strings(&["core.py"]), &reverse);
        assert_eq!(
            closure.into_iter().collect::<Vec<_>>(),
            strings(&["api.py", "core.py", "service.py", "test_api.py"])
        );
    }

    #[test]
    fn ancestor_detection_uses_path_components() {
        assert!(is_ancestor_dir("a", "a/b"));
        assert!(is_ancestor_dir(".", "a"));
        assert!(!is_ancestor_dir("a", "ab/c"));
        assert!(!is_ancestor_dir("a/b", "a"));
        assert!(!is_ancestor_dir("a", "a"));
    }
}
