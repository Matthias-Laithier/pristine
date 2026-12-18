use rustc_hash::FxHashMap;
use tree_sitter::Node;

use super::super::node_str;
use super::super::patterns::{
    collect_block_lexical_locals, collect_for_loop_locals, collect_function_locals, collect_pattern_names,
    extract_params,
};
use super::super::shapes::{KIND_IDENTIFIER, KIND_IGNORED};
use super::ScriptEmitter;

impl<'a> ScriptEmitter<'a> {
    pub(super) fn emit_jsx(&mut self, node: Node<'_>, scope: Option<usize>, depth: usize) {
        let name = node.child_by_field_name("name");
        self.out.pieces(&["(", self.table.kind_name(node.kind_id())]);
        let mut cursor = node.walk();
        let mut advanced = cursor.goto_first_child();
        while advanced {
            self.emit_jsx_child(cursor.node(), name, scope, depth);
            advanced = cursor.goto_next_sibling();
        }
        self.out.push(")");
    }

    fn emit_jsx_child(&mut self, child: Node<'_>, name: Option<Node<'_>>, scope: Option<usize>, depth: usize) {
        if self.table.flags(child.kind_id()) & KIND_IGNORED != 0 {
            return;
        }
        if name.is_some_and(|name| name.id() == child.id()) {
            let tag = node_str(self.content, child);
            self.out.pieces(&["(jsx_tag:", tag, ")"]);
            return;
        }
        self.emit(child, scope, false, depth + 1);
    }

    pub(super) fn emit_catch(&mut self, node: Node<'_>, scope: Option<usize>, depth: usize) {
        let bound = collect_pattern_names(self.content, node.child_by_field_name("parameter"));
        let child = self.push_scope(FxHashMap::default(), bound, scope);
        self.out.push("(catch_clause");
        self.emit_children(node, Some(child), depth);
        self.out.push(")");
    }

    pub(super) fn emit_for_loop(&mut self, node: Node<'_>, scope: Option<usize>, depth: usize) {
        let bound = collect_for_loop_locals(self.content, node, self.table);
        let loop_scope = if bound.is_empty() {
            scope
        } else {
            Some(self.push_scope(FxHashMap::default(), bound, scope))
        };
        self.out.pieces(&["(", self.table.kind_name(node.kind_id())]);
        self.emit_children(node, loop_scope, depth);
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

    pub(super) fn emit_class(&mut self, node: Node<'_>, scope: Option<usize>, depth: usize) {
        self.out.pieces(&["(", self.table.kind_name(node.kind_id())]);
        let name = node.child_by_field_name("name");
        if let Some(name) = name.filter(|name| self.table.flags(name.kind_id()) & KIND_IDENTIFIER != 0) {
            self.emit_identifier(name, scope);
        }
        let mut cursor = node.walk();
        let mut advanced = cursor.goto_first_child();
        while advanced {
            let child = cursor.node();
            let named = name.is_some_and(|name| name.id() == child.id());
            if !named && self.table.flags(child.kind_id()) & KIND_IGNORED == 0 {
                self.emit(child, None, false, depth + 1);
            }
            advanced = cursor.goto_next_sibling();
        }
        self.out.push(")");
    }

    pub(super) fn emit_generic(&mut self, node: Node<'_>, scope: Option<usize>, depth: usize) {
        let kind = self.table.kind_name(node.kind_id());
        if !self.has_content(node) {
            self.out.pieces(&["(", kind, ":", node_str(self.content, node), ")"]);
            return;
        }
        self.out.pieces(&["(", kind]);
        self.emit_children(node, scope, depth);
        self.out.push(")");
    }

    fn has_content(&self, node: Node<'_>) -> bool {
        let mut cursor = node.walk();
        let mut advanced = cursor.goto_first_child();
        while advanced {
            if self.table.flags(cursor.node().kind_id()) & KIND_IGNORED == 0 {
                return true;
            }
            advanced = cursor.goto_next_sibling();
        }
        false
    }

    pub(super) fn emit_block(&mut self, node: Node<'_>, scope: Option<usize>, depth: usize) {
        let locals = collect_block_lexical_locals(self.content, node, self.table);
        let block_scope = if locals.is_empty() {
            scope
        } else {
            Some(self.push_scope(FxHashMap::default(), locals, scope))
        };
        self.out.push("(statement_block");
        self.emit_children(node, block_scope, depth);
        self.out.push(")");
    }

    pub(super) fn emit_children(&mut self, node: Node<'_>, scope: Option<usize>, depth: usize) {
        let mut cursor = node.walk();
        let mut advanced = cursor.goto_first_child();
        while advanced {
            let child = cursor.node();
            if self.table.flags(child.kind_id()) & KIND_IGNORED == 0 {
                self.emit(child, scope, false, depth + 1);
            }
            advanced = cursor.goto_next_sibling();
        }
    }
}
