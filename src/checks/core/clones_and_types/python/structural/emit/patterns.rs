use tree_sitter::Node;

use super::super::super::super::python_dump::{for_each_named_child, text_of};
use super::super::emitter::{MAX_DEPTH, PyEmitter};
use super::super::shapes::{
    FLAG_CASE_PATTERN, FLAG_DICT_PATTERN, FLAG_KEYWORD_PATTERN, FLAG_PATTERN_GROUP, FLAG_VALUE_PATTERN, PyTag,
};
use super::statements::emit_binding_node;

pub fn emit_as_pattern(emitter: &mut PyEmitter<'_>, node: Node<'_>, scope: Option<usize>, depth: usize) {
    emitter.out.push("(as_pattern");
    let alias = emitter.table.child(node, emitter.table.fields.alias);
    for_each_named_child(node, |child| {
        if Some(child) == alias {
            emit_binding_node(emitter, child, scope, depth + 1);
        } else if emitter.table.flags(child.kind_id()) & FLAG_CASE_PATTERN != 0 {
            emit_pattern(emitter, child, scope, depth + 1);
        } else {
            emitter.emit(child, scope, depth + 1);
        }
    });
    emitter.out.push(")");
}

pub fn emit_case_clause(emitter: &mut PyEmitter<'_>, node: Node<'_>, scope: Option<usize>, depth: usize) {
    emitter.out.push("(case_clause");
    for_each_named_child(node, |child| {
        if emitter.table.flags(child.kind_id()) & FLAG_CASE_PATTERN != 0 {
            emit_pattern(emitter, child, scope, depth + 1);
        } else {
            emitter.emit(child, scope, depth + 1);
        }
    });
    emitter.out.push(")");
}

pub fn emit_pattern(emitter: &mut PyEmitter<'_>, node: Node<'_>, scope: Option<usize>, depth: usize) {
    if depth > MAX_DEPTH {
        emitter.out.push("...");
        return;
    }
    let kind_id = node.kind_id();
    if emitter.table.tag(kind_id) == PyTag::Identifier {
        emitter.bound(scope, text_of(emitter.text, node));
        return;
    }
    let flags = emitter.table.flags(kind_id);
    if flags & FLAG_KEYWORD_PATTERN != 0 {
        emit_keyword_pattern(emitter, node, scope, depth);
    } else if flags & FLAG_DICT_PATTERN != 0 {
        emit_dict_pattern(emitter, node, scope, depth);
    } else if flags & FLAG_VALUE_PATTERN != 0 {
        emitter.emit(node, scope, depth + 1);
    } else if flags & FLAG_PATTERN_GROUP != 0 {
        emitter.out.pieces(&["(", emitter.table.kind_name(kind_id)]);
        for_each_named_child(node, |child| emit_pattern(emitter, child, scope, depth + 1));
        emitter.out.push(")");
    } else {
        emitter.emit(node, scope, depth + 1);
    }
}

fn emit_keyword_pattern(emitter: &mut PyEmitter<'_>, node: Node<'_>, scope: Option<usize>, depth: usize) {
    emitter.out.push("(keyword_pattern");
    let name = emitter.table.child(node, emitter.table.fields.name);
    for_each_named_child(node, |child| {
        if Some(child) == name {
            emitter.out.pieces(&["name:", text_of(emitter.text, child)]);
        } else {
            emit_pattern(emitter, child, scope, depth + 1);
        }
    });
    emitter.out.push(")");
}

fn emit_dict_pattern(emitter: &mut PyEmitter<'_>, node: Node<'_>, scope: Option<usize>, depth: usize) {
    emitter.out.push("(dict_pattern");
    let key_field = emitter.table.fields.key;
    let mut cursor = node.walk();
    if cursor.goto_first_child() {
        emit_dict_children(emitter, &mut cursor, key_field, scope, depth + 1);
        cursor.goto_parent();
    }
    emitter.out.push(")");
}

fn emit_dict_children(
    emitter: &mut PyEmitter<'_>,
    cursor: &mut tree_sitter::TreeCursor<'_>,
    key_field: Option<std::num::NonZeroU16>,
    scope: Option<usize>,
    depth: usize,
) {
    loop {
        let child = cursor.node();
        if child.is_named() && key_field.is_some() && cursor.field_id() == key_field {
            emitter.emit_at(cursor, scope, depth);
        } else if child.is_named() {
            emit_pattern(emitter, child, scope, depth);
        }
        if !cursor.goto_next_sibling() {
            break;
        }
    }
}
