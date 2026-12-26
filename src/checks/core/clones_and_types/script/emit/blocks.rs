use memchr::memmem;
use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::{Node, TreeCursor};

use crate::syntax::fields::child_by_field_id;

use super::super::node_str;
use super::super::patterns::{
    collect_block_lexical_locals, collect_for_loop_locals, collect_function_locals, collect_pattern_names,
    extract_params,
};
use super::super::shapes::{
    KIND_BLOCK, KIND_CATCH, KIND_CLASS, KIND_COMMENT, KIND_FOR_IN, KIND_FOR_LOOP, KIND_FUNCTION, KIND_IDENTIFIER,
    KIND_IGNORED, KIND_JSX_ELEMENT, KIND_SHORTHAND, KIND_SHORTHAND_PATTERN,
};
use super::ScriptEmitter;

pub(super) const SPECIAL_FLAGS: u32 = KIND_COMMENT
    | KIND_IDENTIFIER
    | KIND_SHORTHAND
    | KIND_SHORTHAND_PATTERN
    | KIND_JSX_ELEMENT
    | KIND_CATCH
    | KIND_FOR_LOOP
    | KIND_FUNCTION
    | KIND_CLASS
    | KIND_BLOCK;

fn has_for_lexical_hint(bytes: &[u8]) -> bool {
    memmem::find(bytes, b"const").is_some()
        || memmem::find(bytes, b"let").is_some()
        || memmem::find(bytes, b"using").is_some()
}

fn has_block_lexical_hint(bytes: &[u8]) -> bool {
    has_for_lexical_hint(bytes) || memmem::find(bytes, b"class").is_some()
}

impl<'a> ScriptEmitter<'a> {
    pub(super) fn emit_catch(&mut self, cursor: &mut TreeCursor<'_>, scope: Option<usize>, depth: usize) {
        let node = cursor.node();
        let exact_mark = self.exact.begin_branch(node, node.kind_id(), self.table);
        let parameter = child_by_field_id(node, self.table.field_parameter);
        let bound = collect_pattern_names(self.text, parameter, self.table);
        let child = self.push_scope(FxHashMap::default(), bound, scope);
        self.out.push("(catch_clause");
        self.emit_children(cursor, Some(child), depth);
        self.out.push(")");
        self.exact.end_branch(exact_mark, node, self.text.as_bytes());
    }

    fn push_locals_if_any(&mut self, locals: FxHashSet<&'a str>, scope: Option<usize>) -> Option<usize> {
        if locals.is_empty() {
            scope
        } else {
            Some(self.push_scope(FxHashMap::default(), locals, scope))
        }
    }

    pub(super) fn emit_for_loop(&mut self, cursor: &mut TreeCursor<'_>, scope: Option<usize>, depth: usize) {
        let node = cursor.node();
        let kind_id = node.kind_id();
        let exact_mark = self.exact.begin_branch(node, kind_id, self.table);
        let has_locals =
            self.table.flags(kind_id) & KIND_FOR_IN != 0 && has_for_lexical_hint(node_str(self.text, node).as_bytes());
        let loop_scope = if has_locals {
            let bound = collect_for_loop_locals(self.text, node, self.table);
            self.push_locals_if_any(bound, scope)
        } else {
            scope
        };
        self.out.pieces(&["(", self.table.kind_name(kind_id)]);
        self.emit_children(cursor, loop_scope, depth);
        self.out.push(")");
        self.exact.end_branch(exact_mark, node, self.text.as_bytes());
    }

    pub(super) fn emit_nested_function(&mut self, node: Node<'_>, scope: Option<usize>, depth: usize) {
        let (param_names, header) = extract_params(self.text, node, self.table);
        let body = child_by_field_id(node, self.table.field_body);
        let params: FxHashMap<&str, usize> = param_names
            .iter()
            .enumerate()
            .map(|(index, name)| (*name, index))
            .collect();
        let mut locals_pool = body
            .map(|body| collect_function_locals(self.text, body, self.table))
            .unwrap_or_default();
        locals_pool.retain(|name| !params.contains_key(name));
        let child = self.push_scope(params, locals_pool, scope);
        self.out
            .pieces(&["(", self.table.kind_name(node.kind_id()), ":", &header]);
        if let Some(name) = child_by_field_id(node, self.table.field_name)
            && self.table.flags(name.kind_id()) & KIND_IDENTIFIER != 0
        {
            self.emit_identifier(name, scope);
        }
        if let Some(body) = body {
            self.emit(body, Some(child), true, depth + 1);
        }
        self.out.push(")");
    }

    pub(super) fn emit_class(&mut self, cursor: &mut TreeCursor<'_>, scope: Option<usize>, depth: usize) {
        let node = cursor.node();
        self.out.pieces(&["(", self.table.kind_name(node.kind_id())]);
        let name = child_by_field_id(node, self.table.field_name);
        if let Some(name) = name.filter(|name| self.table.flags(name.kind_id()) & KIND_IDENTIFIER != 0) {
            self.emit_identifier(name, scope);
        }
        let name_id = name.map(|name| name.id());
        if !cursor.goto_first_child() {
            self.out.push(")");
            return;
        }
        loop {
            self.emit_class_child(cursor, name_id, depth);
            if !cursor.goto_next_sibling() {
                break;
            }
        }
        cursor.goto_parent();
        self.out.push(")");
    }

    fn emit_class_child(&mut self, cursor: &mut TreeCursor<'_>, name_id: Option<usize>, depth: usize) {
        let child = cursor.node();
        if name_id != Some(child.id()) && self.table.flags(child.kind_id()) & KIND_IGNORED == 0 {
            self.emit_at(cursor, None, false, depth + 1);
        }
    }

    pub(super) fn emit_block(&mut self, cursor: &mut TreeCursor<'_>, scope: Option<usize>, depth: usize) {
        let node = cursor.node();
        let exact_mark = self.exact.begin_branch(node, node.kind_id(), self.table);
        let block_scope = if has_block_lexical_hint(node_str(self.text, node).as_bytes()) {
            let locals = collect_block_lexical_locals(self.text, node, self.table);
            self.push_locals_if_any(locals, scope)
        } else {
            scope
        };
        self.out.push("(statement_block");
        self.emit_children(cursor, block_scope, depth);
        self.out.push(")");
        self.exact.end_branch(exact_mark, node, self.text.as_bytes());
    }

    pub(super) fn emit_children(&mut self, cursor: &mut TreeCursor<'_>, scope: Option<usize>, depth: usize) -> bool {
        if !cursor.goto_first_child() {
            return false;
        }
        self.emit_siblings(cursor, scope, depth)
    }

    pub(super) fn emit_siblings(&mut self, cursor: &mut TreeCursor<'_>, scope: Option<usize>, depth: usize) -> bool {
        let mut emitted = false;
        loop {
            if self.table.flags(cursor.node().kind_id()) & KIND_IGNORED == 0 {
                emitted = true;
                self.emit_at(cursor, scope, false, depth + 1);
            }
            if !cursor.goto_next_sibling() {
                break;
            }
        }
        cursor.goto_parent();
        emitted
    }
}
