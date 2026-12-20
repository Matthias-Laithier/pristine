use std::cell::RefCell;

use tree_sitter::{Node, TreeCursor};

use crate::syntax::parsing::is_async;

use super::super::structural::MINIMUM_FLAT_STATEMENTS;
use super::bindings::{BindingMode, Bindings, collect_bindings, is_path_parent, seed_parameters};

const SEPARATOR: u8 = b'\x1f';

thread_local! {
    static HASH_BUFS: RefCell<(Vec<u8>, Vec<u8>)> = const { RefCell::new((Vec::new(), Vec::new())) };
}

pub(super) fn is_ignored(kind: &str) -> bool {
    matches!(
        kind,
        "line_comment" | "block_comment" | "doc_comment" | "attribute_item"
    )
}

fn is_control_flow(kind: &str) -> bool {
    matches!(
        kind,
        "if_expression" | "match_expression" | "for_expression" | "while_expression" | "loop_expression"
    )
}

pub(super) fn exact_digest(body: Node<'_>, text: &str) -> String {
    HASH_BUFS.with_borrow_mut(|(exact_buf, _)| {
        exact_buf.clear();
        let mut cursor = body.walk();
        hash_exact(&mut cursor, text, exact_buf);
        blake3::hash(exact_buf).to_hex().to_string()
    })
}

pub(super) fn both_digests(
    function: Node<'_>,
    body: Node<'_>,
    text: &str,
    statements: usize,
) -> (String, Option<String>) {
    let mut bindings = Bindings::default();
    let params = seed_parameters(function, text, &mut bindings);
    let mut body_cursor = body.walk();
    collect_bindings(&mut body_cursor, text, &mut bindings, BindingMode::Body);
    HASH_BUFS.with_borrow_mut(|(exact_buf, struct_buf)| {
        exact_buf.clear();
        struct_buf.clear();
        push_token(struct_buf, if is_async(function) { "async" } else { "fn" });
        struct_buf.push(SEPARATOR);
        struct_buf.extend_from_slice(&params.to_le_bytes());
        let mut bufs = DualBufs {
            exact: exact_buf,
            structural: struct_buf,
        };
        let control = hash_both(&mut body_cursor, "", text, &bindings, &mut bufs);
        let exact = blake3::hash(bufs.exact).to_hex().to_string();
        let shape = (control || statements >= MINIMUM_FLAT_STATEMENTS)
            .then(|| blake3::hash(bufs.structural).to_hex().to_string());
        (exact, shape)
    })
}

struct DualBufs<'a> {
    exact: &'a mut Vec<u8>,
    structural: &'a mut Vec<u8>,
}

fn push_token(buf: &mut Vec<u8>, token: &str) {
    buf.push(SEPARATOR);
    buf.extend_from_slice(token.as_bytes());
}

fn push_structural_leaf(
    node: Node<'_>,
    kind: &str,
    parent_kind: &str,
    text: &str,
    bindings: &Bindings<'_>,
    buf: &mut Vec<u8>,
) {
    let name = &text[node.byte_range()];
    let normal = matches!(kind, "identifier" | "self")
        && !is_path_parent(parent_kind)
        && parent_kind != "shorthand_field_initializer";
    if normal && let Some(&index) = bindings.get(name) {
        buf.push(SEPARATOR);
        buf.extend_from_slice(&index.to_le_bytes());
    } else {
        push_token(buf, name);
    }
}

fn push_both_node(
    node: Node<'_>,
    kind: &str,
    parent_kind: &str,
    text: &str,
    bindings: &Bindings<'_>,
    bufs: &mut DualBufs<'_>,
) {
    if node.named_child_count() > 0 {
        push_token(bufs.exact, kind);
        push_token(bufs.structural, kind);
    } else {
        push_token(
            bufs.exact,
            if node.is_named() {
                &text[node.byte_range()]
            } else {
                kind
            },
        );
        push_structural_leaf(node, kind, parent_kind, text, bindings, bufs.structural);
    }
}

fn hash_exact(cursor: &mut TreeCursor<'_>, text: &str, buf: &mut Vec<u8>) {
    let node = cursor.node();
    let kind = node.kind();
    if is_ignored(kind) {
        return;
    }
    if node.named_child_count() > 0 || !node.is_named() {
        push_token(buf, kind);
    } else {
        push_token(buf, &text[node.byte_range()]);
    }
    if !cursor.goto_first_child() {
        return;
    }
    loop {
        hash_exact(cursor, text, buf);
        if !cursor.goto_next_sibling() {
            break;
        }
    }
    cursor.goto_parent();
}

fn hash_both(
    cursor: &mut TreeCursor<'_>,
    parent_kind: &str,
    text: &str,
    bindings: &Bindings<'_>,
    bufs: &mut DualBufs<'_>,
) -> bool {
    let node = cursor.node();
    let kind = node.kind();
    if is_ignored(kind) {
        return false;
    }
    let mut control = is_control_flow(kind);
    push_both_node(node, kind, parent_kind, text, bindings, bufs);
    if !cursor.goto_first_child() {
        return control;
    }
    loop {
        control |= hash_both(cursor, kind, text, bindings, bufs);
        if !cursor.goto_next_sibling() {
            break;
        }
    }
    cursor.goto_parent();
    control
}
