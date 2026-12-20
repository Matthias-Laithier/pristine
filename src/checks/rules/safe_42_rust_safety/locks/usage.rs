use tree_sitter::Node;

use crate::syntax::ParsedFile;

pub(super) fn has_proven_use_after_await(
    parsed: &ParsedFile,
    nodes: &[Node<'_>],
    await_node: Node<'_>,
    shadow_byte: Option<usize>,
    owners: &[&str],
) -> bool {
    nodes.iter().copied().any(|node| {
        node.kind() == "identifier"
            && node.start_byte() > await_node.end_byte()
            && shadow_byte.is_none_or(|limit| node.start_byte() < limit)
            && owners.contains(&parsed.node_text(node))
            && is_value_reference(node)
            && !mutually_exclusive(await_node, node)
    })
}

fn is_value_reference(node: Node<'_>) -> bool {
    let Some(parent) = node.parent() else {
        return true;
    };
    match parent.kind() {
        "field_expression" => parent.child_by_field_name("field") != Some(node),
        "scoped_identifier" => parent.child_by_field_name("name") != Some(node),
        "field_initializer" => parent.child_by_field_name("field") != Some(node),
        "let_declaration" | "parameter" => parent.child_by_field_name("pattern") != Some(node),
        "mut_pattern" => false,
        _ => true,
    }
}

fn mutually_exclusive(left: Node<'_>, right: Node<'_>) -> bool {
    let left_path = ancestor_pairs(left);
    find_lca(right, &left_path)
        .is_some_and(|(lca, left_child_id, right_child_id)| branches_diverge(lca, left_child_id, right_child_id))
}

fn find_lca<'tree>(mut right: Node<'tree>, left_path: &[(usize, usize)]) -> Option<(Node<'tree>, usize, usize)> {
    while let Some(parent) = right.parent() {
        if let Some(left_child_id) = left_child_for_parent(left_path, parent.id()) {
            return Some((parent, left_child_id, right.id()));
        }
        right = parent;
    }
    None
}

fn left_child_for_parent(left_path: &[(usize, usize)], parent_id: usize) -> Option<usize> {
    left_path
        .iter()
        .find(|(ancestor_id, _)| *ancestor_id == parent_id)
        .map(|(_, child_id)| *child_id)
}

fn ancestor_pairs(mut node: Node<'_>) -> Vec<(usize, usize)> {
    let mut pairs = Vec::new();
    while let Some(parent) = node.parent() {
        pairs.push((parent.id(), node.id()));
        node = parent;
    }
    pairs
}

fn branches_diverge(lca: Node<'_>, left_child_id: usize, right_child_id: usize) -> bool {
    if left_child_id == right_child_id {
        return false;
    }
    match lca.kind() {
        "if_expression" => {
            let cond_id = lca.child_by_field_name("condition").map(|node| node.id());
            cond_id != Some(left_child_id) && cond_id != Some(right_child_id)
        }
        "match_block" => true,
        _ => false,
    }
}
