mod declarations;

use std::num::NonZeroU16;

use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::{Node, Tree, TreeCursor};

use crate::checks::core::placement::cohesion::shared::MIN_CLUSTER_SIZE;
use crate::imports::python_statements::parse_python_ast;
use crate::syntax::fields::field_ids;
use crate::syntax::parsing::module_statements;
use crate::syntax::{Language, kind_id_for};

use declarations::{Components, Declarations, declarations, public_names};

const MIN_PUBLIC: usize = 4;

#[derive(Clone, Copy)]
struct PySyntax {
    identifier: u16,
    attribute: u16,
    attr_field: Option<NonZeroU16>,
}

impl PySyntax {
    fn python() -> Self {
        Self {
            identifier: kind_id_for(Language::Python, "identifier"),
            attribute: kind_id_for(Language::Python, "attribute"),
            attr_field: field_ids(Language::Python).attribute,
        }
    }
}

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

fn link_identifier(
    node: Node<'_>,
    text: &str,
    names: &[&str],
    references: &mut FxHashSet<usize>,
    links: &mut Links<'_, '_>,
) -> bool {
    let Some(reference) = text.get(node.byte_range()) else {
        return false;
    };
    let Some(reference_index) = links.components.reference(reference) else {
        return false;
    };
    if !references.insert(reference_index) {
        return false;
    }
    names
        .iter()
        .any(|name| link_name(name, reference, reference_index, links))
}

fn step_cursor(cursor: &mut TreeCursor<'_>, attr_stack: &mut Vec<bool>) -> bool {
    while !cursor.goto_next_sibling() {
        attr_stack.pop();
        if !cursor.goto_parent() {
            return false;
        }
    }
    true
}

fn scan_statement(
    statement: Node<'_>,
    text: &str,
    syntax: PySyntax,
    names: &[&str],
    references: &mut FxHashSet<usize>,
    attr_stack: &mut Vec<bool>,
    links: &mut Links<'_, '_>,
) -> bool {
    references.clear();
    attr_stack.clear();
    let mut cursor = statement.walk();
    loop {
        let node = cursor.node();
        let parent_is_attr = attr_stack.last().copied().unwrap_or(false);
        let skip = parent_is_attr && syntax.attr_field.is_some() && cursor.field_id() == syntax.attr_field;
        let kind = node.kind_id();
        if !skip && kind == syntax.identifier && link_identifier(node, text, names, references, links) {
            return true;
        }
        if !skip && kind != syntax.identifier && node.is_named() && cursor.goto_first_child() {
            attr_stack.push(kind == syntax.attribute);
            continue;
        }
        if !step_cursor(&mut cursor, attr_stack) {
            return false;
        }
    }
}

fn exceeds_limit(
    declarations: Declarations<'_, '_>,
    text: &str,
    syntax: PySyntax,
    components: &mut Components<'_>,
    cluster_limit: usize,
) -> bool {
    let mut edges = FxHashSet::default();
    let mut references = FxHashSet::default();
    let mut attr_stack = Vec::new();
    let mut links = Links {
        components,
        edges: &mut edges,
        cluster_limit,
    };
    for (statement, names) in declarations {
        if scan_statement(
            statement,
            text,
            syntax,
            &names,
            &mut references,
            &mut attr_stack,
            &mut links,
        ) {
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
    let syntax = PySyntax::python();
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
    if exceeds_limit(declarations, text, syntax, &mut components, cluster_limit) {
        return String::new();
    }
    format_clusters(&public_names, &mut components, cluster_limit)
}

pub(crate) fn python_clusters(text: &str) -> String {
    parse_python_ast(text).map_or_else(String::new, |tree| python_clusters_with_tree(text, &tree))
}
