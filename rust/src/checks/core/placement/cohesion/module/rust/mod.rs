mod declarations;
mod imports;
mod references;
#[cfg(test)]
mod tests;

use rustc_hash::FxHashSet;
use tree_sitter::{Node, Tree};

use crate::checks::core::placement::cohesion::shared::{Graph, Set, compact_clusters, link_all};
use crate::checks::core::placement::common::{base_name, dir_of, is_test_directory, is_test_name};
use crate::imports::rust_imports::is_rust_test_support;
use crate::reports::outcomes::CohesionFacts;
use crate::syntax::{Language, parse_tree};

use declarations::{
    Declarations, active_items, declarations, exempt_content, pure_barrel as pure_barrel_items, supported_context,
};
use imports::encoded_imports;
use references::collect_references;

const MIN_PUBLIC: usize = 4;
const EXEMPT_NAMES: &[&str] = &[
    "mod.rs",
    "lib.rs",
    "main.rs",
    "consts.rs",
    "constants.rs",
    "types.rs",
    "models.rs",
    "paths.rs",
];

pub(crate) fn exempt_path(path: &str) -> bool {
    if !path.ends_with(".rs") {
        return false;
    }
    let name = base_name(path);
    EXEMPT_NAMES.contains(&name) || is_rust_test_support(path) || is_test_directory(dir_of(path)) || is_test_name(name)
}

pub(crate) fn pure_barrel(text: &str) -> bool {
    if !text.contains("use") {
        return false;
    }
    parse_tree(Language::Rust, text.as_bytes()).is_some_and(|tree| {
        !tree.root_node().has_error()
            && active_items(text, tree.root_node()).is_some_and(|items| pure_barrel_items(&items))
    })
}

fn link_item(graph: &mut Graph, name: Option<&str>, references: &[&str]) {
    let Some(hub) = name.or_else(|| references.first().copied()) else {
        return;
    };
    let targets: Set = references
        .iter()
        .copied()
        .filter(|reference| *reference != hub)
        .map(str::to_string)
        .collect();
    link_all(graph, hub, &targets);
}

fn linked_clusters(text: &str, declarations: Declarations<'_, '_>) -> String {
    let declared: FxHashSet<&str> = declarations.items.iter().filter_map(|(_, name)| *name).collect();
    let public: Set = declarations.public.iter().map(|name| (*name).to_string()).collect();
    let mut graph = Graph::default();
    let mut seen = FxHashSet::default();
    let mut found = Vec::new();
    for (item, name) in &declarations.items {
        collect_references(text, item, &declared, &mut seen, &mut found);
        link_item(&mut graph, *name, &found);
    }
    compact_clusters(&public, &graph)
}

fn clusters(text: &str, root: Node<'_>) -> String {
    let Some(items) = active_items(text, root) else {
        return String::new();
    };
    if exempt_content(&items) || !supported_context(&items) {
        return String::new();
    }
    let declarations = declarations(text, items);
    if declarations.public.len() < MIN_PUBLIC {
        return String::new();
    }
    linked_clusters(text, declarations)
}

pub(crate) fn rust_facts_with_tree(path: &str, text: &str, tree: &Tree) -> Option<CohesionFacts> {
    if exempt_path(path) {
        return None;
    }
    let imports = encoded_imports(text, tree);
    let clusters = if tree.root_node().has_error() {
        String::new()
    } else {
        clusters(text, tree.root_node())
    };
    Some((clusters, imports))
}

pub(crate) fn rust_facts(path: &str, text: &str) -> Option<CohesionFacts> {
    if exempt_path(path) {
        return None;
    }
    let Some(tree) = parse_tree(Language::Rust, text.as_bytes()) else {
        return Some((String::new(), String::new()));
    };
    rust_facts_with_tree(path, text, &tree)
}
