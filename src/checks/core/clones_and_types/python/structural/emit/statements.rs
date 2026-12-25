use std::num::NonZeroU16;

use tree_sitter::{Node, TreeCursor};

use super::super::super::super::python_dump::text_of;
use super::super::emitter::{MAX_DEPTH, PyEmitter};
use super::super::shapes::{FLAG_AS_PATTERN_TARGET, FLAG_BINDING_GROUP, PyTag};

pub fn emit_binding(emitter: &mut PyEmitter<'_>, cursor: &mut TreeCursor<'_>, scope: Option<usize>, depth: usize) {
    if depth > MAX_DEPTH {
        emitter.out.push("...");
        return;
    }
    let node = cursor.node();
    let kind_id = node.kind_id();
    if emitter.table.tag(kind_id) == PyTag::Identifier {
        emitter.bound(scope, text_of(emitter.text, node));
        return;
    }
    let flags = emitter.table.flags(kind_id);
    if flags & FLAG_AS_PATTERN_TARGET != 0 {
        emit_as_pattern_target(emitter, cursor, scope, depth + 1);
    } else if flags & FLAG_BINDING_GROUP != 0 {
        emit_binding_group(emitter, cursor, kind_id, scope, depth + 1);
    } else {
        emitter.emit_at(cursor, scope, depth + 1);
    }
}

fn emit_as_pattern_target(
    emitter: &mut PyEmitter<'_>,
    cursor: &mut TreeCursor<'_>,
    scope: Option<usize>,
    depth: usize,
) {
    if !cursor.goto_first_child() {
        return;
    }
    loop {
        if cursor.node().is_named() {
            emit_binding(emitter, cursor, scope, depth);
            break;
        }
        if !cursor.goto_next_sibling() {
            break;
        }
    }
    cursor.goto_parent();
}

fn emit_binding_group(
    emitter: &mut PyEmitter<'_>,
    cursor: &mut TreeCursor<'_>,
    kind_id: u16,
    scope: Option<usize>,
    depth: usize,
) {
    emitter.out.pieces(&["(", emitter.table.kind_name(kind_id)]);
    if cursor.goto_first_child() {
        emit_binding_children(emitter, cursor, scope, depth);
        cursor.goto_parent();
    }
    emitter.out.push(")");
}

fn emit_binding_children(emitter: &mut PyEmitter<'_>, cursor: &mut TreeCursor<'_>, scope: Option<usize>, depth: usize) {
    loop {
        if cursor.node().is_named() {
            emit_binding(emitter, cursor, scope, depth);
        }
        if !cursor.goto_next_sibling() {
            break;
        }
    }
}

pub fn emit_binding_node(emitter: &mut PyEmitter<'_>, node: Node<'_>, scope: Option<usize>, depth: usize) {
    let mut cursor = node.walk();
    emit_binding(emitter, &mut cursor, scope, depth);
}

pub fn emit_assignment(emitter: &mut PyEmitter<'_>, cursor: &mut TreeCursor<'_>, scope: Option<usize>, depth: usize) {
    emitter.out.push("(assignment");
    let fields = &emitter.table.fields;
    emit_assign_children(
        emitter,
        cursor,
        fields.left,
        fields.type_field,
        fields.right,
        scope,
        depth + 1,
    );
    emitter.out.push(")");
}

pub fn emit_augmented_assignment(
    emitter: &mut PyEmitter<'_>,
    cursor: &mut TreeCursor<'_>,
    scope: Option<usize>,
    depth: usize,
) {
    emitter.out.push("(augmented_assignment");
    let fields = &emitter.table.fields;
    emit_augmented_children(
        emitter,
        cursor,
        fields.left,
        fields.operator,
        fields.right,
        scope,
        depth + 1,
    );
    emitter.out.push(")");
}

fn emit_assign_children(
    emitter: &mut PyEmitter<'_>,
    cursor: &mut TreeCursor<'_>,
    left: Option<NonZeroU16>,
    type_field: Option<NonZeroU16>,
    right: Option<NonZeroU16>,
    scope: Option<usize>,
    depth: usize,
) {
    if !cursor.goto_first_child() {
        return;
    }
    loop {
        let field = cursor.field_id();
        if field.is_some() && field == left {
            emit_binding(emitter, cursor, scope, depth);
        } else if field.is_some() && (field == type_field || field == right) {
            emitter.emit_at(cursor, scope, depth);
        }
        if !cursor.goto_next_sibling() {
            break;
        }
    }
    cursor.goto_parent();
}

fn emit_augmented_children(
    emitter: &mut PyEmitter<'_>,
    cursor: &mut TreeCursor<'_>,
    left: Option<NonZeroU16>,
    operator: Option<NonZeroU16>,
    right: Option<NonZeroU16>,
    scope: Option<usize>,
    depth: usize,
) {
    if !cursor.goto_first_child() {
        return;
    }
    loop {
        let field = cursor.field_id();
        if field.is_some() && field == left {
            emit_binding(emitter, cursor, scope, depth);
        } else if field.is_some() && field == operator {
            emitter.out.pieces(&["op:", text_of(emitter.text, cursor.node())]);
        } else if field.is_some() && field == right {
            emitter.emit_at(cursor, scope, depth);
        }
        if !cursor.goto_next_sibling() {
            break;
        }
    }
    cursor.goto_parent();
}
