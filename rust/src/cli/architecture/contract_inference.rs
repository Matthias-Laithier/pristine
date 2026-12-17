use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use super::graph::{ArchitectureBackend, DependencyGraph, ImportEdge, cyclic_components, scoped_graph};
use super::paths::{is_inspected_dir, posix_parent, posix_parts};

pub const SERVICE_DIR_NAMES: &[&str] = &["services", "adapters", "clients", "integrations"];
pub const COMMON_LAYER_NAMES: &[&str] = &[
    "api",
    "routes",
    "routers",
    "web",
    "cli",
    "services",
    "application",
    "domain",
    "core",
    "models",
    "db",
    "infra",
    "storage",
];
pub const ISOLATED_CANDIDATES: &[&str] = &["src/features", "features", "src/modules", "modules"];
pub const EXCLUDE_CANDIDATES: &[&str] = &["generated", "dist", "build"];
const MIN_ISOLATED_SUBDIRS: usize = 2;
const MIN_LAYER_PATH: usize = 2;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InferredContract {
    pub exclude: Vec<String>,
    pub service_dirs: Vec<String>,
    pub layers: Vec<String>,
    pub isolated: Vec<String>,
}

fn layer_rank(name: &str) -> usize {
    COMMON_LAYER_NAMES
        .iter()
        .position(|candidate| *candidate == name)
        .expect("layer name comes from COMMON_LAYER_NAMES")
}

fn collect_service_dirs(directory: &Path, found: &mut BTreeSet<String>) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_inspected_dir(&name) {
            continue;
        }
        if SERVICE_DIR_NAMES.contains(&name.as_str()) {
            found.insert(name);
        }
        collect_service_dirs(&entry.path(), found);
    }
}

pub fn detect_service_dirs(target: &Path) -> Vec<String> {
    let mut found = BTreeSet::new();
    collect_service_dirs(target, &mut found);
    found.into_iter().collect()
}

fn visible_subdir_count(directory: &Path) -> usize {
    if !directory.is_dir() {
        return 0;
    }
    let Ok(entries) = fs::read_dir(directory) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            entry.path().is_dir() && is_inspected_dir(&name)
        })
        .count()
}

pub fn detect_isolated(target: &Path) -> Vec<String> {
    ISOLATED_CANDIDATES
        .iter()
        .filter(|candidate| visible_subdir_count(&target.join(candidate)) >= MIN_ISOLATED_SUBDIRS)
        .map(|candidate| format!("{candidate}/*"))
        .collect()
}

pub fn detect_excludes(target: &Path) -> Vec<String> {
    EXCLUDE_CANDIDATES
        .iter()
        .filter(|name| target.join(name).is_dir())
        .map(|name| format!("{name}/**"))
        .collect()
}

fn layer_name_for_path(path: &str) -> Option<&'static str> {
    let parent = posix_parent(path);
    posix_parts(&parent)
        .into_iter()
        .rev()
        .find_map(|part| COMMON_LAYER_NAMES.iter().find(|name| **name == part).copied())
}

fn layer_dag(prod_edges: &[ImportEdge]) -> DependencyGraph {
    let mut raw: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut layer_cache: BTreeMap<String, Option<&'static str>> = BTreeMap::new();
    for edge in prod_edges {
        let source_layer = *layer_cache
            .entry(edge.source.clone())
            .or_insert_with(|| layer_name_for_path(&edge.source));
        let target_layer = *layer_cache
            .entry(edge.target.clone())
            .or_insert_with(|| layer_name_for_path(&edge.target));
        if let (Some(source), Some(target)) = (source_layer, target_layer)
            && source != target
        {
            raw.entry(source.to_string()).or_default().insert(target.to_string());
            raw.entry(target.to_string()).or_default();
        }
    }
    let graph: DependencyGraph = raw
        .into_iter()
        .map(|(node, children)| (node, children.into_iter().collect()))
        .collect();
    let cyclic_nodes: BTreeSet<String> = cyclic_components(&graph).into_iter().flatten().collect();
    graph
        .into_iter()
        .filter(|(node, _)| !cyclic_nodes.contains(node))
        .map(|(node, children)| {
            let children = children
                .into_iter()
                .filter(|child| !cyclic_nodes.contains(child))
                .collect();
            (node, children)
        })
        .collect()
}

fn best_layer_from(node: &str, graph: &DependencyGraph, memo: &mut BTreeMap<String, Vec<String>>) -> Vec<String> {
    if let Some(cached) = memo.get(node) {
        return cached.clone();
    }
    let children = graph.get(node).cloned().unwrap_or_default();
    if children.is_empty() {
        let path = vec![node.to_string()];
        memo.insert(node.to_string(), path.clone());
        return path;
    }
    let best_tail = children
        .iter()
        .map(|child| best_layer_from(child, graph, memo))
        .min_by(|first, second| {
            second
                .len()
                .cmp(&first.len())
                .then_with(|| layer_rank(&first[0]).cmp(&layer_rank(&second[0])))
        })
        .expect("nonempty children produce a path");
    let mut path = vec![node.to_string()];
    path.extend(best_tail);
    memo.insert(node.to_string(), path.clone());
    path
}

fn longer_then_ranked(first: &[String], second: &[String]) -> std::cmp::Ordering {
    second
        .len()
        .cmp(&first.len())
        .then_with(|| layer_rank(&first[0]).cmp(&layer_rank(&second[0])))
}

pub fn infer_layers(prod_edges: &[ImportEdge]) -> Vec<String> {
    let dag = layer_dag(prod_edges);
    if dag.is_empty() {
        return Vec::new();
    }
    let mut memo = BTreeMap::new();
    let mut nodes: Vec<&String> = dag.keys().collect();
    nodes.sort_by_key(|node| layer_rank(node));
    let candidates: Vec<Vec<String>> = nodes
        .into_iter()
        .map(|node| best_layer_from(node, &dag, &mut memo))
        .collect();
    let longest = candidates
        .iter()
        .min_by(|first, second| longer_then_ranked(first, second))
        .expect("nonempty DAG produces candidates");
    if longest.len() >= MIN_LAYER_PATH {
        longest.clone()
    } else {
        Vec::new()
    }
}

pub fn infer_contract(target: &Path, backend: &dyn ArchitectureBackend) -> InferredContract {
    let excludes = detect_excludes(target);
    let scoped = scoped_graph(target, &excludes, backend);
    InferredContract {
        exclude: excludes,
        service_dirs: detect_service_dirs(target),
        layers: infer_layers(&scoped.prod_edges),
        isolated: detect_isolated(target),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::architecture::test_support::{FakeBackend, TestDir, edge, strings};

    fn write_init_sample(temp: &TestDir) -> (Vec<String>, Vec<ImportEdge>) {
        let files = [
            "src/api/routes.py",
            "src/services/users.py",
            "src/domain/user.py",
            "src/db/repo.py",
            "src/adapters/http.py",
            "src/features/auth/login.py",
            "src/features/billing/invoice.py",
            "generated/schema.py",
            "dist/bundle.js",
        ];
        for file in files {
            temp.write(file, "VALUE = 1\n");
        }
        let edges = vec![
            edge(
                &temp.absolute("src/api/routes.py"),
                &temp.absolute("src/services/users.py"),
            ),
            edge(
                &temp.absolute("src/services/users.py"),
                &temp.absolute("src/domain/user.py"),
            ),
            edge(&temp.absolute("src/domain/user.py"), &temp.absolute("src/db/repo.py")),
        ];
        (files.iter().map(|file| temp.absolute(file)).collect(), edges)
    }

    #[test]
    fn infers_the_sample_contract() {
        let temp = TestDir::new();
        let (files, edges) = write_init_sample(&temp);
        let backend = FakeBackend::new(files, edges);
        let inferred = infer_contract(temp.path(), &backend);
        assert_eq!(inferred.exclude, strings(&["generated/**", "dist/**"]));
        assert_eq!(inferred.service_dirs, strings(&["adapters", "services"]));
        assert_eq!(inferred.layers, strings(&["api", "services", "domain", "db"]));
        assert_eq!(inferred.isolated, strings(&["src/features/*"]));
        let discoveries = backend.discoveries.lock().expect("discovery log");
        assert_eq!(discoveries[0].1, strings(&["generated/**", "dist/**"]));
    }

    #[test]
    fn service_detection_prunes_vendored_hidden_and_test_directories() {
        let temp = TestDir::new();
        temp.write("src/services/app.py", "");
        temp.write("node_modules/clients/index.js", "");
        temp.write("tests/integrations/test_api.py", "");
        temp.write(".hidden/adapters/client.py", "");
        temp.write("src/__pycache__/integrations/cache.py", "");
        assert_eq!(detect_service_dirs(temp.path()), strings(&["services"]));
    }

    #[test]
    fn isolated_detection_requires_two_visible_subdirectories() {
        let temp = TestDir::new();
        temp.write("features/one/a.py", "");
        temp.write("features/two/b.py", "");
        temp.write("features/tests/c.py", "");
        temp.write("src/modules/only/a.py", "");
        assert_eq!(detect_isolated(temp.path()), strings(&["features/*"]));
        assert_eq!(detect_excludes(temp.path()), Vec::<String>::new());
        temp.write("build/output.js", "");
        assert_eq!(detect_excludes(temp.path()), strings(&["build/**"]));
    }

    #[test]
    fn layer_inference_uses_longest_dag_path_and_drops_cycles() {
        let edges = vec![
            edge("src/api/routes.py", "src/services/users.py"),
            edge("src/services/users.py", "src/domain/user.py"),
            edge("src/domain/user.py", "src/db/repo.py"),
        ];
        assert_eq!(infer_layers(&edges), strings(&["api", "services", "domain", "db"]));
        let cyclic = vec![
            edge("src/api/routes.py", "src/domain/user.py"),
            edge("src/domain/user.py", "src/api/routes.py"),
            edge("src/services/users.py", "src/domain/user.py"),
        ];
        assert_eq!(infer_layers(&cyclic), Vec::<String>::new());
        assert_eq!(
            infer_layers(&[edge("src/api/routes.py", "src/api/other.py")]),
            Vec::<String>::new()
        );
    }
}
