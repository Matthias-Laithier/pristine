use std::collections::HashMap;

use tree_sitter::Node;

use crate::syntax::python_scopes::own_scope_nodes;
use crate::syntax::{ParsedFile, named_children};

const ASSIGNMENT_KINDS: &[&str] = &["assignment", "augmented_assignment"];
const MUTATING_METHODS: &[&str] = &["append", "extend", "insert", "add", "update", "setdefault"];

fn store_target(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    if ASSIGNMENT_KINDS.contains(&node.kind()) {
        let target = node.child_by_field_name("left")?;
        let holder = if target.kind() == "subscript" {
            target.child_by_field_name("value")
        } else {
            Some(target)
        }?;
        return (holder.kind() == "identifier").then(|| parsed.node_text(holder).to_string());
    }
    if node.kind() != "call" {
        return None;
    }
    let function = node
        .child_by_field_name("function")
        .filter(|fun| fun.kind() == "attribute")?;
    let method = parsed.text_of(function.child_by_field_name("attribute")).unwrap_or("");
    if !MUTATING_METHODS.contains(&method) {
        return None;
    }
    let receiver = function.child_by_field_name("object")?;
    (receiver.kind() == "identifier").then(|| parsed.node_text(receiver).to_string())
}

fn scope_stores<'tree>(parsed: &ParsedFile, scope: Node<'tree>) -> HashMap<String, Vec<Node<'tree>>> {
    let mut stores: HashMap<String, Vec<Node<'tree>>> = HashMap::new();
    for node in own_scope_nodes(scope) {
        if let Some(target) = store_target(parsed, node) {
            stores.entry(target).or_default().push(node);
        }
    }
    stores
}

pub(crate) fn assigned_values<'tree>(
    parsed: &ParsedFile,
    scope: Node<'tree>,
    name: &str,
    before: Node<'tree>,
) -> Vec<Node<'tree>> {
    let earlier: Vec<Node<'tree>> = scope_stores(parsed, scope)
        .get(name)
        .into_iter()
        .flatten()
        .copied()
        .filter(|node| node.end_byte() < before.start_byte())
        .collect();
    let mut stored: Vec<Node<'tree>> = earlier
        .iter()
        .filter(|node| ASSIGNMENT_KINDS.contains(&node.kind()))
        .filter_map(|node| node.child_by_field_name("right"))
        .collect();
    if stored.is_empty() {
        return stored;
    }
    for node in earlier.iter().filter(|node| node.kind() == "call") {
        stored.extend(
            node.child_by_field_name("arguments")
                .map(named_children)
                .unwrap_or_default(),
        );
    }
    stored
}
