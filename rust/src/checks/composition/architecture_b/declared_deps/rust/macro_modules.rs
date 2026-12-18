use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::syntax::{named_subtree, node_text};

pub(super) fn names<'a>(tree: &tree_sitter::Tree, text: &'a str) -> FxHashSet<&'a str> {
    let mut names = FxHashSet::default();
    for node in named_subtree(tree.root_node()) {
        if node.kind() == "token_tree" && inside_macro(node) {
            scan_token_tree(node, text, &mut names);
        }
    }
    names
}

fn inside_macro(node: Node<'_>) -> bool {
    let mut current = node.parent();
    while let Some(ancestor) = current {
        if ancestor.kind() == "macro_invocation" {
            return true;
        }
        current = ancestor.parent();
    }
    false
}

fn scan_token_tree<'a>(node: Node<'_>, text: &'a str, names: &mut FxHashSet<&'a str>) {
    let mut cursor = node.walk();
    let children: Vec<Node<'_>> = node.children(&mut cursor).collect();
    for window in children.windows(3) {
        if let Some(name) = module_name(window, text) {
            names.insert(name);
        }
    }
}

fn module_name<'a>(nodes: &[Node<'_>], text: &'a str) -> Option<&'a str> {
    let module = nodes.first()?;
    let name = nodes.get(1)?;
    let end = nodes.get(2)?;
    if module.kind() != "mod" || name.kind() != "identifier" {
        return None;
    }
    let inline = end.kind() == "token_tree" && node_text(text, *end).trim_start().starts_with('{');
    (end.kind() == ";" || inline).then(|| node_text(text, *name).trim_start_matches("r#"))
}
