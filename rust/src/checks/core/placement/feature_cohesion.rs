use std::collections::{BTreeMap, BTreeSet};

use rustc_hash::{FxHashMap, FxHashSet};

use crate::checks::core::placement::clusters::{Graph, Set, connected_clusters};
use crate::checks::core::placement::common::{base_name, dir_of, finding, source_path};
use crate::checks::core::placement::layout::{directory_status, is_fast_test_name};
use crate::checks::definitions::{PathCheck, PathCheckContext};
use crate::imports::barrels::pure_barrels;
use crate::imports::edges::{ImportEdge, SourceFile, cwd_realpath};
use crate::imports::repository::graph::build_import_graph_at;
use crate::reports::findings::{Finding, Severity};

const CHECK_ID: &str = "STR-12";
const MIN_CLUSTER_SIZE: usize = 2;
const MIN_CLUSTERS: usize = 2;
const ERROR_CLUSTERS: usize = 3;

type Outgoing = FxHashMap<String, Vec<String>>;

fn outgoing_graph(edges: &[ImportEdge], barrels: &FxHashSet<String>) -> Outgoing {
    let mut outgoing = Outgoing::default();
    for edge in edges {
        if edge.source != edge.target && !barrels.contains(&edge.source) && !barrels.contains(&edge.target) {
            outgoing
                .entry(edge.source.clone())
                .or_default()
                .push(edge.target.clone());
        }
    }
    outgoing
}

fn bfs_from(starts: &[String], seen: &mut Set, graph: &Outgoing, prefix: &str) {
    let mut pending = starts.to_vec();
    while let Some(node) = pending.pop() {
        let fresh: Vec<String> = graph
            .get(&node)
            .into_iter()
            .flat_map(|nodes| nodes.iter())
            .filter(|candidate| !seen.contains(*candidate) && (prefix.is_empty() || candidate.starts_with(prefix)))
            .cloned()
            .collect();
        seen.extend(fresh.iter().cloned());
        pending.extend(fresh);
    }
}

fn reverse_sub(direct: &Set, sub_seen: &Set, outgoing: &Outgoing) -> Set {
    let back: Vec<String> = sub_seen
        .iter()
        .filter(|node| {
            outgoing
                .get(*node)
                .is_some_and(|neighbors| neighbors.iter().any(|neighbor| direct.contains(neighbor)))
        })
        .cloned()
        .collect();
    if back.is_empty() {
        return Set::default();
    }
    let mut local_in: FxHashMap<String, Vec<String>> = FxHashMap::default();
    for source in sub_seen {
        for target in outgoing.get(source).into_iter().flatten() {
            if sub_seen.contains(target) {
                local_in.entry(target.clone()).or_default().push(source.clone());
            }
        }
    }
    let mut seen: Set = back.iter().cloned().collect();
    let mut pending = back;
    while let Some(node) = pending.pop() {
        let fresh: Vec<String> = local_in
            .get(&node)
            .into_iter()
            .flat_map(|nodes| nodes.iter())
            .filter(|candidate| !seen.contains(*candidate))
            .cloned()
            .collect();
        seen.extend(fresh.iter().cloned());
        pending.extend(fresh);
    }
    seen
}

fn add_active_edges(active: &Set, direct: &Set, outgoing: &Outgoing, neighbors: &mut Graph) {
    for node in active {
        for target in outgoing.get(node).into_iter().flatten() {
            if active.contains(target) && !(direct.contains(node) && direct.contains(target)) {
                neighbors.entry(node.clone()).or_default().insert(target.clone());
                neighbors.entry(target.clone()).or_default().insert(node.clone());
            }
        }
    }
}

fn active_neighbors(files: &[String], direct: &Set, outgoing: &Outgoing, directory: &str) -> Graph {
    let prefix = if directory == "." {
        String::new()
    } else {
        format!("{directory}/")
    };
    let mut neighbors = Graph::default();
    let mut sub_starts = Vec::new();
    for file in files {
        for neighbor in outgoing.get(file).into_iter().flatten() {
            if direct.contains(neighbor) {
                neighbors.entry(file.clone()).or_default().insert(neighbor.clone());
                neighbors.entry(neighbor.clone()).or_default().insert(file.clone());
            } else if prefix.is_empty() || neighbor.starts_with(&prefix) {
                sub_starts.push(neighbor.clone());
            }
        }
    }
    if sub_starts.is_empty() {
        return neighbors;
    }
    let mut out_seen: Set = direct.union(&sub_starts.iter().cloned().collect()).cloned().collect();
    bfs_from(&sub_starts, &mut out_seen, outgoing, &prefix);
    let sub_seen: Set = out_seen.difference(direct).cloned().collect();
    let active_sub = reverse_sub(direct, &sub_seen, outgoing);
    if !active_sub.is_empty() {
        let active: Set = direct.union(&active_sub).cloned().collect();
        add_active_edges(&active, direct, outgoing, &mut neighbors);
    }
    neighbors
}

fn directory_finding(
    directory: &str,
    files: &[String],
    outgoing: &Outgoing,
    checked: &FxHashSet<String>,
) -> Option<Finding> {
    let direct: Set = files.iter().cloned().collect();
    let neighbors = active_neighbors(files, &direct, outgoing, directory);
    if neighbors.len() < MIN_CLUSTER_SIZE * MIN_CLUSTERS {
        return None;
    }
    let connected: Set = files
        .iter()
        .filter(|file| neighbors.contains_key(*file))
        .cloned()
        .collect();
    if connected.len() < MIN_CLUSTER_SIZE * MIN_CLUSTERS {
        return None;
    }
    let clusters: Vec<Vec<String>> = connected_clusters(&connected, &neighbors)
        .into_iter()
        .filter(|cluster| cluster.len() >= MIN_CLUSTER_SIZE)
        .map(|cluster| {
            let mut names: Vec<String> = cluster.into_iter().collect();
            names.sort_unstable();
            names
        })
        .collect();
    if clusters.len() < MIN_CLUSTERS {
        return None;
    }
    let groups = clusters
        .iter()
        .map(|cluster| {
            format!(
                "({})",
                cluster
                    .iter()
                    .map(|path| base_name(path))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    let severity = if clusters.len() >= ERROR_CLUSTERS {
        Severity::Error
    } else {
        Severity::Warning
    };
    let path = files.iter().filter(|path| checked.contains(*path)).min()?;
    Some(finding(
        path,
        1,
        CHECK_ID,
        severity,
        format!(
            "directory '{directory}' holds {} disconnected feature groups {groups}; move each feature into its own subdirectory",
            clusters.len()
        ),
    ))
}

fn candidate_dirs(
    sources: &FxHashMap<String, SourceFile>,
    barrels: &FxHashSet<String>,
    checked: &FxHashSet<String>,
) -> BTreeMap<String, Vec<String>> {
    let mut by_dir: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut checked_dirs = BTreeSet::new();
    let mut paths: Vec<&String> = sources.keys().collect();
    paths.sort();
    for path in paths {
        if barrels.contains(path) {
            continue;
        }
        let weird = path.contains("//")
            || path.contains("/./")
            || path.starts_with("./")
            || path.ends_with('/')
            || path.ends_with("/.");
        let normalized = if weird { source_path(path) } else { path.clone() };
        let directory = dir_of(&normalized);
        if !directory_status(directory).1 {
            continue;
        }
        let name = base_name(&normalized);
        if name.ends_with(".d.ts") || name.contains(".stories.") || is_fast_test_name(name) {
            continue;
        }
        let parent = if directory.is_empty() { "." } else { directory }.to_string();
        by_dir.entry(parent.clone()).or_default().push(path.clone());
        if checked.contains(path) {
            checked_dirs.insert(parent);
        }
    }
    checked_dirs
        .into_iter()
        .filter_map(|directory| {
            let files = by_dir.get(&directory)?;
            (files.len() >= MIN_CLUSTER_SIZE * MIN_CLUSTERS).then(|| (directory, files.clone()))
        })
        .collect()
}

pub(crate) fn check_feature_cohesion_at(paths: &[String], base: &str) -> Vec<Finding> {
    let checked: FxHashSet<String> = paths.iter().cloned().collect();
    let graph = build_import_graph_at(paths, base, None);
    let barrels = pure_barrels(&graph.sources);
    let candidates = candidate_dirs(&graph.sources, &barrels, &checked);
    if candidates.is_empty() {
        return Vec::new();
    }
    let outgoing = outgoing_graph(&graph.edges, &barrels);
    candidates
        .into_iter()
        .filter_map(|(directory, files)| directory_finding(&directory, &files, &outgoing, &checked))
        .collect()
}

pub(crate) fn check_feature_cohesion(ctx: &PathCheckContext) -> Vec<Finding> {
    check_feature_cohesion_at(ctx.files, &cwd_realpath())
}

pub(crate) const CHECK: PathCheck = PathCheck {
    check_id: CHECK_ID,
    title: "Mixed Features in Directory",
    summary: "Non-exempt directories holding two or more disconnected multi-file import clusters (excluding pure barrel re-export files), proving separate features live flat in the same folder. Warning for 2 groups, error for 3 or more.",
    run: check_feature_cohesion,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::core::placement::common::test_support::TempRepo;

    #[test]
    fn flags_two_and_three_disconnected_feature_clusters() {
        let repo = TempRepo::new("features");
        let files = [
            ("app/__init__.py", ""),
            ("app/auth_service.py", "def verify() -> bool:\n    return True\n"),
            (
                "app/auth_routes.py",
                "from app.auth_service import verify\ndef login() -> bool:\n    return verify()\n",
            ),
            ("app/billing_service.py", "def debit() -> int:\n    return 1\n"),
            (
                "app/billing_routes.py",
                "from app.billing_service import debit\ndef charge() -> int:\n    return debit()\n",
            ),
        ];
        for (path, text) in files {
            repo.write(path, text);
        }
        let paths = repo.paths(&files.map(|(path, _)| path));
        let findings = check_feature_cohesion_at(&paths, repo.root());
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].severity, Severity::Warning);

        let scripts = [
            ("src/authApi.ts", "export const auth = 1;\n"),
            (
                "src/authView.ts",
                "import { auth } from './authApi';\nexport const viewA = auth;\n",
            ),
            ("src/billApi.ts", "export const bill = 2;\n"),
            (
                "src/billView.ts",
                "import { bill } from './billApi';\nexport const viewB = bill;\n",
            ),
            ("src/cartApi.ts", "export const cart = 3;\n"),
            (
                "src/cartView.ts",
                "import { cart } from './cartApi';\nexport const viewC = cart;\n",
            ),
        ];
        for (path, text) in scripts {
            repo.write(path, text);
        }
        let paths = repo.paths(&scripts.map(|(path, _)| path));
        let findings = check_feature_cohesion_at(&paths, repo.root());
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].severity, Severity::Error);
    }

    #[test]
    fn allows_cohesive_features_and_transitive_subdirectory_connections() {
        let repo = TempRepo::new("cohesive");
        let files = [
            (
                "src/main.ts",
                "import { app } from './app';\nexport const start = app;\n",
            ),
            (
                "src/app.ts",
                "import { home } from './pages/home';\nexport const app = home;\n",
            ),
            (
                "src/pages/home.ts",
                "import { fetchData } from '../api';\nexport const home = fetchData;\n",
            ),
            (
                "src/api.ts",
                "import { parseItem } from './parser';\nexport const fetchData = parseItem;\n",
            ),
            ("src/parser.ts", "export const parseItem = 1;\n"),
        ];
        for (path, text) in files {
            repo.write(path, text);
        }
        let paths = repo.paths(&files.map(|(path, _)| path));
        assert!(check_feature_cohesion_at(&paths, repo.root()).is_empty());
    }

    #[test]
    fn shared_downstream_helper_does_not_merge_clusters() {
        let repo = TempRepo::new("downstream");
        let files = [
            ("src/sub/util.ts", "export const util = 1;\n"),
            (
                "src/authApi.ts",
                "import { util } from './sub/util';\nexport const auth = util;\n",
            ),
            (
                "src/authView.ts",
                "import { auth } from './authApi';\nexport const viewA = auth;\n",
            ),
            (
                "src/billApi.ts",
                "import { util } from './sub/util';\nexport const bill = util;\n",
            ),
            (
                "src/billView.ts",
                "import { bill } from './billApi';\nexport const viewB = bill;\n",
            ),
        ];
        for (path, text) in files {
            repo.write(path, text);
        }
        let paths = repo.paths(&files.map(|(path, _)| path));
        let findings = check_feature_cohesion_at(&paths, repo.root());
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].path, "src/authApi.ts");
    }

    #[test]
    fn subset_scans_do_not_leak_findings_to_unchecked_files() {
        let repo = TempRepo::new("feature-subset");
        let files = [
            (
                "app/__init__.py",
                "from app.auth_routes import login\n__all__ = ['login']\n",
            ),
            ("app/auth_service.py", "def verify() -> bool:\n    return True\n"),
            (
                "app/auth_routes.py",
                "from app.auth_service import verify\ndef login() -> bool:\n    return verify()\n",
            ),
            ("app/billing_service.py", "def debit() -> int:\n    return 1\n"),
            (
                "app/billing_routes.py",
                "from app.billing_service import debit\ndef charge() -> int:\n    return debit()\n",
            ),
            ("app/test_app.py", "def test_ok() -> None:\n    assert True\n"),
        ];
        for (path, text) in files {
            repo.write(path, text);
        }
        assert!(check_feature_cohesion_at(&repo.paths(&["app/__init__.py"]), repo.root()).is_empty());
        assert!(check_feature_cohesion_at(&repo.paths(&["app/test_app.py"]), repo.root()).is_empty());
        let subset = repo.paths(&["app/billing_routes.py"]);
        let findings = check_feature_cohesion_at(&subset, repo.root());
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].path, "app/billing_routes.py");
    }
}
