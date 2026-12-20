use tree_sitter::{Node, TreeCursor};

use crate::syntax::node_text;

pub(super) fn is_skipped_kind(kind: &str) -> bool {
    matches!(
        kind,
        "attribute_item"
            | "inner_attribute_item"
            | "line_comment"
            | "block_comment"
            | "doc_comment"
            | "string_literal"
            | "raw_string_literal"
    )
}

pub(super) fn advance_cursor(cursor: &mut TreeCursor<'_>) -> bool {
    loop {
        if cursor.goto_next_sibling() {
            return true;
        }
        if !cursor.goto_parent() {
            return false;
        }
    }
}

pub(super) fn scan_macro<'a>(node: Node<'_>, text: &'a str, out: &mut impl FnMut(&'a str)) {
    if !node_text(text, node).contains("mod") {
        return;
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "token_tree" {
            scan_token_tree(child, text, out);
        }
    }
}

fn scan_token_tree<'a>(node: Node<'_>, text: &'a str, out: &mut impl FnMut(&'a str)) {
    if !node_text(text, node).contains("mod") {
        return;
    }
    let mut cursor = node.walk();
    if !cursor.goto_first_child() {
        return;
    }
    let mut prev2: Option<Node<'_>> = None;
    let mut prev1: Option<Node<'_>> = None;
    loop {
        let current = cursor.node();
        if let (Some(module), Some(name)) = (prev2, prev1)
            && let Some(found) = module_name(module, name, current, text)
        {
            out(found);
        }
        if current.kind() == "token_tree" {
            scan_token_tree(current, text, out);
        }
        prev2 = prev1;
        prev1 = Some(current);
        if !cursor.goto_next_sibling() {
            break;
        }
    }
}

fn module_name<'a>(module: Node<'_>, name: Node<'_>, end: Node<'_>, text: &'a str) -> Option<&'a str> {
    if module.kind() != "mod" || name.kind() != "identifier" {
        return None;
    }
    let inline = end.kind() == "token_tree" && node_text(text, end).trim_start().starts_with('{');
    (end.kind() == ";" || inline).then(|| node_text(text, name).trim_start_matches("r#"))
}
