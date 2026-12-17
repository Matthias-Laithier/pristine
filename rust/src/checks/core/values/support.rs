//! Small helpers shared by the value checks.

use tree_sitter::Node;

/// Last named child, guarded the way the tree-sitter 0.27 API requires.
pub fn last_named_child<'a>(node: Node<'a>) -> Option<Node<'a>> {
    node.named_child_count()
        .checked_sub(1)
        .and_then(|index| u32::try_from(index).ok())
        .and_then(|index| node.named_child(index))
}
