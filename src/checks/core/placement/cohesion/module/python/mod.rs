mod declarations;

use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::{Node, Tree};

use crate::checks::core::placement::cohesion::shared::MIN_CLUSTER_SIZE;
use crate::checks::core::placement::common::is_plain_identifier as plain_identifier;
use crate::imports::python_statements::parse_python_ast;
use crate::syntax::parsing::module_statements;

use declarations::{Components, Declarations, declarations, public_names};

const MIN_PUBLIC: usize = 4;

struct Links<'a, 'tree> {
    components: &'a mut Components<'tree>,
    edges: &'a mut FxHashSet<(usize, usize)>,
    cluster_limit: usize,
}

fn link_name(name: &str, reference: &str, reference_index: usize, links: &mut Links<'_, '_>) -> bool {
    if name == reference {
        return false;
    }
    let name_index = links.components.index(name);
    let edge = (name_index.min(reference_index), name_index.max(reference_index));
    if !links.edges.insert(edge) {
        return false;
    }
    links.components.link(name_index, reference_index) > links.cluster_limit
}

fn link_node(
    node: Node<'_>,
    text: &str,
    identifier_kind: u16,
    names: &[&str],
    references: &mut FxHashSet<usize>,
    links: &mut Links<'_, '_>,
) -> bool {
    if node.kind_id() != identifier_kind || !plain_identifier(node) {
        return false;
    }
    let Some(reference) = text.get(node.byte_range()) else {
        return false;
    };
    let Some(reference_index) = links.components.reference(reference) else {
        return false;
    };
    if !references.insert(reference_index) {
        return false;
    }
    for name in names {
        if link_name(name, reference, reference_index, links) {
            return true;
        }
    }
    false
}

fn scan_statement(
    statement: Node<'_>,
    text: &str,
    identifier_kind: u16,
    names: &[&str],
    links: &mut Links<'_, '_>,
) -> bool {
    let mut references = FxHashSet::default();
    let mut pending = vec![statement];
    while let Some(node) = pending.pop() {
        if link_node(node, text, identifier_kind, names, &mut references, links) {
            return true;
        }
        let mut cursor = node.walk();
        pending.extend(node.named_children(&mut cursor));
    }
    false
}

fn exceeds_limit(
    declarations: Declarations<'_, '_>,
    text: &str,
    identifier_kind: u16,
    components: &mut Components<'_>,
    cluster_limit: usize,
) -> bool {
    let mut edges = FxHashSet::default();
    let mut links = Links {
        components,
        edges: &mut edges,
        cluster_limit,
    };
    for (statement, names) in declarations {
        if scan_statement(statement, text, identifier_kind, &names, &mut links) {
            return true;
        }
    }
    false
}

fn format_clusters(public_names: &FxHashSet<&str>, components: &mut Components<'_>, cluster_limit: usize) -> String {
    let mut groups: FxHashMap<usize, Vec<&str>> = FxHashMap::default();
    for &name in public_names {
        let index = components.index(name);
        let root = components.root(index);
        groups.entry(root).or_default().push(name);
    }
    let mut clusters: Vec<Vec<&str>> = groups.into_values().collect();
    if clusters.iter().any(|cluster| cluster.len() > cluster_limit) {
        return String::new();
    }
    for cluster in &mut clusters {
        cluster.sort_unstable();
    }
    clusters.sort_unstable_by(|first, second| first[0].cmp(second[0]));
    clusters
        .iter()
        .map(|cluster| cluster.join(","))
        .collect::<Vec<_>>()
        .join("|")
}

pub(crate) fn python_clusters_with_tree(text: &str, tree: &Tree) -> String {
    if tree.root_node().has_error() {
        return String::new();
    }
    let identifier_kind = tree.language().id_for_node_kind("identifier", true);
    let statements = module_statements(tree.root_node());
    let public_names = public_names(text, &statements);
    if public_names.len() < MIN_PUBLIC {
        return String::new();
    }
    let declarations = declarations(text, statements);
    let declared: FxHashSet<&str> = declarations
        .iter()
        .flat_map(|(_, names)| names.iter().copied())
        .collect();
    let mut components = Components::new(&declared, &public_names);
    let cluster_limit = public_names.len().saturating_sub(MIN_CLUSTER_SIZE);
    if exceeds_limit(declarations, text, identifier_kind, &mut components, cluster_limit) {
        return String::new();
    }
    format_clusters(&public_names, &mut components, cluster_limit)
}

pub(crate) fn python_clusters(text: &str) -> String {
    parse_python_ast(text).map_or_else(String::new, |tree| python_clusters_with_tree(text, &tree))
}
