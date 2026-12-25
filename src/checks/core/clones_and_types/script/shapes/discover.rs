use tree_sitter::{Node, TreeCursor};

use crate::syntax::ParsedFile;
use crate::syntax::fields::child_by_field_id;

use super::build::ShapeTable;
use super::{KIND_CONTAINER, KIND_FUNCTION, KIND_STATEMENT, SCRIPT_FUNCTIONS};

pub const MINIMUM_STATEMENTS: usize = 6;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Walk {
    Descend,
    Skip,
    Stop,
}

pub fn walk_named<'a>(root: Node<'a>, mut visit: impl FnMut(Node<'a>) -> Walk) {
    let mut cursor = root.walk();
    loop {
        let mut descend = true;
        match visit_current(&cursor, &mut visit) {
            Walk::Stop => return,
            Walk::Skip => descend = false,
            Walk::Descend => {}
        }
        if descend && cursor.goto_first_child() {
            continue;
        }
        if !advance(&mut cursor) {
            return;
        }
    }
}

fn visit_current<'a>(cursor: &TreeCursor<'a>, visit: &mut impl FnMut(Node<'a>) -> Walk) -> Walk {
    if cursor.node().is_named() {
        visit(cursor.node())
    } else {
        Walk::Descend
    }
}

pub fn for_each_named_child<'a>(node: Node<'a>, mut visit: impl FnMut(Node<'a>)) {
    let mut cursor = node.walk();
    let mut advanced = cursor.goto_first_child();
    while advanced {
        if cursor.node().is_named() {
            visit(cursor.node());
        }
        advanced = cursor.goto_next_sibling();
    }
}

pub fn long_script_functions<'a>(parsed: &'a ParsedFile, table: &ShapeTable) -> Vec<(Node<'a>, Node<'a>)> {
    if parsed.total_named() == 0 {
        return long_script_functions_in_tree(parsed.root(), table);
    }
    parsed
        .nodes_of(SCRIPT_FUNCTIONS)
        .into_iter()
        .filter_map(|function| long_body_of(function, table).map(|body| (function, body)))
        .collect()
}

pub fn long_script_functions_in_tree<'a>(root: Node<'a>, table: &ShapeTable) -> Vec<(Node<'a>, Node<'a>)> {
    let mut found = Vec::new();
    walk_named(root, |node| {
        if table.flags(node.kind_id()) & KIND_FUNCTION != 0
            && let Some(body) = long_body_of(node, table)
        {
            found.push((node, body));
        }
        Walk::Descend
    });
    found
}

fn advance(cursor: &mut TreeCursor<'_>) -> bool {
    loop {
        if cursor.goto_next_sibling() {
            return true;
        }
        if !cursor.goto_parent() {
            return false;
        }
    }
}

fn long_body_of<'a>(function: Node<'a>, table: &ShapeTable) -> Option<Node<'a>> {
    let body = child_by_field_id(function, table.field_body)?;
    if i32::from(body.kind_id()) != table.block_id() || body.named_child_count() == 0 {
        return None;
    }
    long_with_table(body, table).then_some(body)
}

fn long_with_table(body: Node<'_>, table: &ShapeTable) -> bool {
    let mut count = 0usize;
    let mut reached = false;
    walk_named(body, |node| {
        let flags = table.flags(node.kind_id());
        if flags & KIND_STATEMENT != 0 {
            count += 1;
        }
        if count >= MINIMUM_STATEMENTS {
            reached = true;
            return Walk::Stop;
        }
        if flags & KIND_CONTAINER != 0 {
            Walk::Descend
        } else {
            Walk::Skip
        }
    });
    reached
}
