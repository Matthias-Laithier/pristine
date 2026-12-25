use std::num::NonZeroU16;

use tree_sitter::TreeCursor;

use super::super::super::super::python_dump::text_of;
use super::super::emitter::PyEmitter;

pub fn emit_scope_statement(emitter: &mut PyEmitter<'_>, cursor: &mut TreeCursor<'_>) -> bool {
    let kind = emitter.table.kind_name(cursor.node().kind_id());
    emitter.out.pieces(&["(", kind]);
    if cursor.goto_first_child() {
        emit_scope_names(emitter, cursor);
        cursor.goto_parent();
    }
    emitter.out.push(")");
    true
}

fn emit_scope_names(emitter: &mut PyEmitter<'_>, cursor: &mut TreeCursor<'_>) {
    loop {
        let child = cursor.node();
        if child.is_named() {
            emitter.out.pieces(&["name:", text_of(emitter.text, child)]);
        }
        if !cursor.goto_next_sibling() {
            break;
        }
    }
}

pub fn emit_attribute(
    emitter: &mut PyEmitter<'_>,
    cursor: &mut TreeCursor<'_>,
    scope: Option<usize>,
    depth: usize,
) -> bool {
    let node = cursor.node();
    let fields = &emitter.table.fields;
    let Some(attribute) = emitter.table.child(node, fields.attribute) else {
        return false;
    };
    if emitter.table.child(node, fields.object).is_none() {
        return false;
    }
    emitter.out.push("(attribute");
    emit_child_with_field(emitter, cursor, fields.object, scope, depth + 1);
    emitter.out.pieces(&["attr:", text_of(emitter.text, attribute)]);
    emitter.out.push(")");
    true
}

pub fn emit_keyword_argument(
    emitter: &mut PyEmitter<'_>,
    cursor: &mut TreeCursor<'_>,
    scope: Option<usize>,
    depth: usize,
) -> bool {
    let node = cursor.node();
    let fields = &emitter.table.fields;
    let Some(name) = emitter.table.child(node, fields.name) else {
        return false;
    };
    if emitter.table.child(node, fields.value).is_none() {
        return false;
    }
    emitter.out.push("(keyword_argument");
    emitter.out.pieces(&["name:", text_of(emitter.text, name)]);
    emit_child_with_field(emitter, cursor, fields.value, scope, depth + 1);
    emitter.out.push(")");
    true
}

fn emit_child_with_field(
    emitter: &mut PyEmitter<'_>,
    cursor: &mut TreeCursor<'_>,
    target: Option<NonZeroU16>,
    scope: Option<usize>,
    depth: usize,
) {
    if target.is_none() || !cursor.goto_first_child() {
        return;
    }
    loop {
        if cursor.field_id() == target {
            emitter.emit_at(cursor, scope, depth);
            break;
        }
        if !cursor.goto_next_sibling() {
            break;
        }
    }
    cursor.goto_parent();
}
