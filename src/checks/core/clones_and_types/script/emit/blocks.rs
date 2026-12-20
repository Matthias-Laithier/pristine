use rustc_hash::FxHashMap;
use tree_sitter::{Node, TreeCursor};

use super::super::node_str;
use super::super::patterns::{
    collect_block_lexical_locals, collect_for_loop_locals, collect_function_locals, collect_pattern_names,
    extract_params,
};
use super::super::shapes::{KIND_IDENTIFIER, KIND_IGNORED};
use super::ScriptEmitter;

impl<'a> ScriptEmitter<'a> {
    pub(super) fn emit_jsx(&mut self, cursor: &mut TreeCursor<'_>, scope: Option<usize>, depth: usize) {
        let node = cursor.node();
        let name_id = node.child_by_field_name("name").map(|name| name.id());
        self.out.pieces(&["(", self.table.kind_name(node.kind_id())]);
        if !cursor.goto_first_child() {
            self.out.push(")");
            return;
        }
        loop {
            self.emit_jsx_child(cursor, name_id, scope, depth);
            if !cursor.goto_next_sibling() {
                break;
            }
        }
        cursor.goto_parent();
        self.out.push(")");
    }

    fn emit_jsx_child(
        &mut self,
        cursor: &mut TreeCursor<'_>,
        name_id: Option<usize>,
        scope: Option<usize>,
        depth: usize,
    ) {
        let child = cursor.node();
        if self.table.flags(child.kind_id()) & KIND_IGNORED != 0 {
            return;
        }
        if name_id == Some(child.id()) {
            let tag = node_str(self.content, child);
            self.out.pieces(&["(jsx_tag:", tag, ")"]);
            return;
        }
        self.emit_at(cursor, scope, false, depth + 1);
    }

    pub(super) fn emit_catch(&mut self, cursor: &mut TreeCursor<'_>, scope: Option<usize>, depth: usize) {
        let bound = collect_pattern_names(self.content, cursor.node().child_by_field_name("parameter"));
        let child = self.push_scope(FxHashMap::default(), bound, scope);
        self.out.push("(catch_clause");
        self.emit_children(cursor, Some(child), depth);
        self.out.push(")");
    }

    pub(super) fn emit_for_loop(&mut self, cursor: &mut TreeCursor<'_>, scope: Option<usize>, depth: usize) {
        let node = cursor.node();
        let bound = collect_for_loop_locals(self.content, node, self.table);
        let loop_scope = if bound.is_empty() {
            scope
        } else {
            Some(self.push_scope(FxHashMap::default(), bound, scope))
        };
        self.out.pieces(&["(", self.table.kind_name(node.kind_id())]);
        self.emit_children(cursor, loop_scope, depth);
        self.out.push(")");
    }

    pub(super) fn emit_nested_function(&mut self, node: Node<'_>, scope: Option<usize>, depth: usize) {
        let (param_names, header) = extract_params(self.content, node);
        let body = node.child_by_field_name("body");
        let params: FxHashMap<&str, usize> = param_names
            .iter()
            .enumerate()
            .map(|(index, name)| (*name, index))
            .collect();
        let mut locals_pool = body
            .map(|body| collect_function_locals(self.content, body, self.table))
            .unwrap_or_default();
        locals_pool.retain(|name| !params.contains_key(name));
        let child = self.push_scope(params, locals_pool, scope);
        self.out
            .pieces(&["(", self.table.kind_name(node.kind_id()), ":", &header]);
        if let Some(name) = node.child_by_field_name("name")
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
        let name = node.child_by_field_name("name");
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

    pub(super) fn emit_generic(&mut self, cursor: &mut TreeCursor<'_>, scope: Option<usize>, depth: usize) {
        let node = cursor.node();
        let kind = self.table.kind_name(node.kind_id());
        if node.child_count() == 0 {
            self.out.pieces(&["(", kind, ":", node_str(self.content, node), ")"]);
            return;
        }
        let mark = self.out.mark();
        self.out.pieces(&["(", kind]);
        if self.emit_children(cursor, scope, depth) {
            self.out.push(")");
            return;
        }
        self.out.rollback(mark);
        self.out.pieces(&["(", kind, ":", node_str(self.content, node), ")"]);
    }

    pub(super) fn emit_block(&mut self, cursor: &mut TreeCursor<'_>, scope: Option<usize>, depth: usize) {
        let locals = collect_block_lexical_locals(self.content, cursor.node(), self.table);
        let block_scope = if locals.is_empty() {
            scope
        } else {
            Some(self.push_scope(FxHashMap::default(), locals, scope))
        };
        self.out.push("(statement_block");
        self.emit_children(cursor, block_scope, depth);
        self.out.push(")");
    }

    pub(super) fn emit_children(&mut self, cursor: &mut TreeCursor<'_>, scope: Option<usize>, depth: usize) -> bool {
        if !cursor.goto_first_child() {
            return false;
        }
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
