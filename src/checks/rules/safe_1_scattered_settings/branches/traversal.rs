use tree_sitter::{Node, TreeCursor};

pub(crate) fn find_clause<'tree>(container: Node<'tree>, kind: &str) -> Option<Node<'tree>> {
    let mut cursor = container.walk();
    if !cursor.goto_first_child() {
        return None;
    }
    loop {
        let child = cursor.node();
        if child.is_named() && child.kind() == kind {
            return Some(child);
        }
        if !cursor.goto_next_sibling() {
            return None;
        }
    }
}

fn advance_owned(cursor: &mut TreeCursor<'_>, depth: &mut usize) -> bool {
    while !cursor.goto_next_sibling() {
        if *depth <= 1 || !cursor.goto_parent() {
            return false;
        }
        *depth -= 1;
    }
    true
}

pub(crate) fn any_owned_node(root: Node<'_>, stops: &[&str], pred: impl Fn(Node<'_>) -> bool) -> bool {
    let mut cursor = root.walk();
    if !cursor.goto_first_child() {
        return false;
    }
    let mut depth = 1usize;
    loop {
        let node = cursor.node();
        let keep = node.is_named() && !stops.contains(&node.kind());
        if keep && pred(node) {
            return true;
        }
        if keep && cursor.goto_first_child() {
            depth += 1;
            continue;
        }
        if !advance_owned(&mut cursor, &mut depth) {
            return false;
        }
    }
}
