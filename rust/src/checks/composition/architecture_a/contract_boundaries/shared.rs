pub use super::super::common::{SCRIPT_NOISE, Sources, preserve_newlines, qualify};
use crate::contract::{OwnershipRule, matches_glob};
use crate::files::paths::{pure_path_string, pure_posix_parts};
use crate::imports::edges::{ImportEdge, SourceFile};
use crate::imports::python_statements::python_imports;
use crate::imports::rust_imports::{external_crates_in_imports, extract_rust_imports};
use crate::imports::script_imports::specifiers::script_external_imports;
use crate::syntax::{Language, parse_tree};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::VecDeque;
pub const CHECK_ID: &str = "DEP-7";
pub const PYTHON_SUFFIX: &str = ".py";
pub const RUST_SUFFIX: &str = ".rs";
pub const FUNCTION_PREFIX_WINDOW: usize = 32;
pub const SUMMARY: &str = "Enforces optional pristine.toml or [tool.pristine] layers (direct and transitive one-way top-down flow), cross-boundary import restrictions, isolated sibling feature directories, forbidden module imports, and declarative ownership rules.";
pub type Violation = Option<(Vec<String>, usize)>;
pub fn resolve_call(raw: &str, bindings: &FxHashMap<String, String>, line: usize) -> (String, String, bool, usize) {
    let head = raw.split('.').next().unwrap_or(raw);
    let is_bound = bindings.contains_key(head);
    let resolved = if is_bound {
        qualify(raw, bindings).unwrap_or_else(|| raw.to_string())
    } else {
        raw.to_string()
    };
    (raw.to_string(), resolved, is_bound, line)
}
pub fn reason_suffix(reason: &str) -> String {
    if reason.is_empty() {
        String::new()
    } else {
        format!("; {reason}")
    }
}
pub fn join_parts(parts: &[&str]) -> String {
    let mut prefix = String::new();
    for (index, part) in parts.iter().enumerate() {
        if index == 0 && (*part == "/" || *part == "//") {
            prefix.push_str(part);
            continue;
        }
        let separator = if prefix.is_empty() || prefix.ends_with('/') {
            ""
        } else {
            "/"
        };
        prefix.push_str(separator);
        prefix.push_str(part);
    }
    pure_path_string(&prefix)
}
pub fn isolated_group(path: &str, pattern: &str) -> Option<String> {
    let parts = pure_posix_parts(path);
    let cleaned = pattern.trim_end_matches('/');
    let pattern_parts = pure_posix_parts(cleaned);
    if parts.len() <= pattern_parts.len() {
        return None;
    }
    let prefix = join_parts(&parts[..pattern_parts.len()]);
    matches_glob(&prefix, cleaned).then_some(prefix)
}
pub fn module_matches(imported: &str, forbidden: &str) -> bool {
    imported == forbidden
        || imported.starts_with(&format!("{forbidden}."))
        || imported.starts_with(&format!("{forbidden}/"))
}
fn rust_external_imports(source: &SourceFile) -> Vec<(String, usize)> {
    let Some(tree) = parse_tree(Language::Rust, source.text().as_bytes()) else {
        return Vec::new();
    };
    let imports: Vec<_> = extract_rust_imports(source.text(), &tree)
        .into_iter()
        .filter(|import| !import.in_test)
        .collect();
    external_crates_in_imports(&imports)
        .into_iter()
        .map(|(line, name)| (name, line))
        .collect()
}

pub fn external_imports(source: &SourceFile) -> Vec<(String, usize)> {
    if source.path.ends_with(RUST_SUFFIX) {
        return rust_external_imports(source);
    }
    if source.path.ends_with(PYTHON_SUFFIX) {
        python_imports(source.text())
            .into_iter()
            .filter(|statement| statement.level == 0 && !statement.module.is_empty())
            .map(|statement| (statement.module, statement.line))
            .collect()
    } else {
        script_external_imports(source.text(), false)
    }
}
pub fn ownership_message(kind: &str, name: &str, rule: &OwnershipRule) -> String {
    format!(
        "ownership violation: {kind} '{name}' is restricted to {}{}",
        rule.only_in.join(", "),
        reason_suffix(&rule.reason)
    )
}
pub fn graph_nodes(edges: &[ImportEdge]) -> FxHashSet<&str> {
    edges
        .iter()
        .flat_map(|edge| [&edge.source, &edge.target])
        .map(String::as_str)
        .collect()
}
fn sorted_targets((source, targets): (String, FxHashSet<String>)) -> (String, Vec<String>) {
    let mut sorted: Vec<String> = targets.into_iter().collect();
    sorted.sort();
    (source, sorted)
}
pub fn outgoing_non_test(edges: &[ImportEdge], test_nodes: &FxHashSet<&str>) -> FxHashMap<String, Vec<String>> {
    let mut outgoing: FxHashMap<String, FxHashSet<String>> = FxHashMap::default();
    for edge in edges {
        if test_nodes.contains(edge.source.as_str()) || test_nodes.contains(edge.target.as_str()) {
            continue;
        }
        outgoing
            .entry(edge.source.clone())
            .or_default()
            .insert(edge.target.clone());
    }
    outgoing.into_iter().map(sorted_targets).collect()
}
pub fn reconstruct_chain(parents: &FxHashMap<String, Option<String>>, end: &str) -> Vec<String> {
    let mut chain: Vec<String> =
        std::iter::successors(Some(end.to_string()), |current| parents.get(current).cloned().flatten()).collect();
    chain.reverse();
    chain
}
pub fn step_layer_bfs(
    current: &str,
    source_layer: usize,
    outgoing: &FxHashMap<String, Vec<String>>,
    node_layers: &FxHashMap<String, Option<usize>>,
    queue: &mut VecDeque<String>,
    parents: &mut FxHashMap<String, Option<String>>,
) -> Violation {
    for next in outgoing.get(current).into_iter().flatten() {
        if parents.contains_key(next) {
            continue;
        }
        parents.insert(next.clone(), Some(current.to_string()));
        match node_layers.get(next).copied().flatten() {
            Some(layer) if source_layer > layer => {
                return Some((reconstruct_chain(parents, next), layer));
            }
            Some(_) => {}
            None => queue.push_back(next.clone()),
        }
    }
    None
}
pub type RelPaths = FxHashMap<String, String>;
