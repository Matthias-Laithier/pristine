use std::num::NonZeroU16;

use tree_sitter::TreeCursor;

use super::super::super::super::python_dump::text_of;
use super::super::emitter::PyEmitter;
use super::super::shapes::{PyTag, has_unnamed_token};
use super::statements::emit_binding;

pub fn emit_generic(
    emitter: &mut PyEmitter<'_>,
    cursor: &mut TreeCursor<'_>,
    scope: Option<usize>,
    depth: usize,
    tag: PyTag,
    kind: &str,
) {
    let node = cursor.node();
    if tag == PyTag::Generic && emitter.table.is_leaf(node.kind_id()) {
        emitter.out.pieces(&["(", kind, ":", text_of(emitter.text, node), ")"]);
        return;
    }
    let marker = operator_marker(emitter, cursor, tag);
    let mark = emitter.out.mark();
    emitter.out.pieces(&["(", kind]);
    if let Some(marker) = marker {
        emitter.out.push(marker);
    }
    let (named, field_token) = emit_children(emitter, cursor, scope, depth, tag);
    if named || field_token || marker.is_some() {
        emitter.out.push(")");
        return;
    }
    emitter.out.rollback(mark);
    emitter
        .out
        .pieces(&["(", kind, ":", text_of(emitter.text, cursor.node()), ")"]);
}

fn emit_children(
    emitter: &mut PyEmitter<'_>,
    cursor: &mut TreeCursor<'_>,
    scope: Option<usize>,
    depth: usize,
    tag: PyTag,
) -> (bool, bool) {
    if !cursor.goto_first_child() {
        return (false, false);
    }
    let mut named = false;
    let mut field_token = false;
    loop {
        let (child_named, child_field) = emit_child(emitter, cursor, scope, depth, tag);
        named |= child_named;
        field_token |= child_field;
        if !cursor.goto_next_sibling() {
            break;
        }
    }
    cursor.goto_parent();
    (named, field_token)
}

fn emit_child(
    emitter: &mut PyEmitter<'_>,
    cursor: &mut TreeCursor<'_>,
    scope: Option<usize>,
    depth: usize,
    tag: PyTag,
) -> (bool, bool) {
    let child = cursor.node();
    let named = child.is_named();
    let child_kind = child.kind_id();
    let skipped = child_kind == emitter.symbols.comment || child_kind == emitter.symbols.semicolon;
    let field = cursor.field_id();
    let field_token = field.is_some() && !named && !skipped;
    if skipped {
        return (named, field_token);
    }
    if !named {
        if field.is_some() {
            emitter.out.pieces(&["op:", text_of(emitter.text, child)]);
        }
        return (named, field_token);
    }
    if binds_field(emitter, field, tag) {
        emit_binding(emitter, cursor, scope, depth + 1);
    } else {
        emitter.emit_at(cursor, scope, depth + 1);
    }
    (named, field_token)
}

fn operator_marker(emitter: &PyEmitter<'_>, cursor: &mut TreeCursor<'_>, tag: PyTag) -> Option<&'static str> {
    match tag {
        PyTag::Yield if has_unnamed_token(cursor, emitter.table.from_token) => Some("from"),
        PyTag::ForStatement | PyTag::WithStatement | PyTag::ForInClause
            if has_unnamed_token(cursor, emitter.table.async_token) =>
        {
            Some("async")
        }
        _ => None,
    }
}

#[inline]
fn binds_field(emitter: &PyEmitter<'_>, field: Option<NonZeroU16>, tag: PyTag) -> bool {
    match tag {
        PyTag::ForStatement | PyTag::ForInClause => field.is_some() && field == emitter.table.fields.left,
        PyTag::ExceptClause => field.is_some() && field == emitter.table.fields.alias,
        _ => false,
    }
}
