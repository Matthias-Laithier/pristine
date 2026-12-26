mod blocks;
mod exact_tap;
mod generic;
mod jsx;
mod scope;

use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::{Node, TreeCursor};

use super::super::structural::{Slot, Tokens, slot_for};
use super::node_str;
use super::shapes::{
    KIND_BLOCK, KIND_CATCH, KIND_CLASS, KIND_COMMENT, KIND_FOR_LOOP, KIND_FUNCTION, KIND_IDENTIFIER, KIND_JSX_ELEMENT,
    KIND_SHORTHAND, KIND_SHORTHAND_PATTERN, ShapeTable,
};

use blocks::SPECIAL_FLAGS;
use exact_tap::ExactTap;
use scope::ScriptScopeData;

const MAX_DEPTH: usize = 2000;

pub(super) struct ScriptEmitter<'a> {
    pub(super) text: &'a str,
    pub(super) table: &'static ShapeTable,
    scopes: Vec<ScriptScopeData<'a>>,
    pub(super) out: Tokens,
    pub(super) used: Vec<&'a str>,
    pub(super) seen: FxHashSet<Slot>,
    exact: ExactTap,
}

impl<'a> ScriptEmitter<'a> {
    pub fn new(text: &'a str, table: &'static ShapeTable) -> Self {
        Self {
            text,
            table,
            scopes: Vec::new(),
            out: Tokens::with_capacity(4096),
            used: Vec::new(),
            seen: FxHashSet::default(),
            exact: ExactTap::new(),
        }
    }

    pub fn reset(&mut self, header: &str) {
        self.scopes.clear();
        self.out.reset();
        self.out.push(header);
        self.used.clear();
        self.seen.clear();
    }

    pub(super) fn reset_fused(&mut self, header: &str) {
        self.reset(header);
        self.exact.begin();
    }

    pub(super) fn finish_exact(&mut self) -> (String, bool) {
        self.exact.finish()
    }

    fn emit_value(&mut self, raw: &'a str, scope: Option<usize>) {
        let Some(slot) = slot_for(self, scope, raw) else {
            self.out.pieces(&["F:", raw]);
            return;
        };
        if self.seen.insert(slot) {
            self.used.push(raw);
        }
        self.out.slot(slot);
    }

    pub(super) fn emit_identifier(&mut self, node: Node<'_>, scope: Option<usize>) {
        let raw = node_str(self.text, node);
        self.emit_value(raw, scope);
    }

    fn emit_shorthand(&mut self, node: Node<'_>, pair_kind: &str, scope: Option<usize>) {
        let raw = node_str(self.text, node);
        self.out.pieces(&["(", pair_kind]);
        self.out.pieces(&["(property_identifier:", raw, ")"]);
        self.out.push("(:::)");
        self.emit_value(raw, scope);
        self.out.push(")");
    }

    pub(super) fn push_scope(
        &mut self,
        params: FxHashMap<&'a str, usize>,
        locals_pool: FxHashSet<&'a str>,
        parent: Option<usize>,
    ) -> usize {
        let id = self.scopes.len();
        self.scopes.push(ScriptScopeData {
            params,
            locals_pool,
            parent,
            assigned: FxHashMap::default(),
        });
        id
    }

    pub(super) fn emit(&mut self, node: Node<'_>, scope: Option<usize>, is_root_block: bool, depth: usize) {
        let mut cursor = node.walk();
        self.emit_at(&mut cursor, scope, is_root_block, depth);
    }

    pub(super) fn emit_at(
        &mut self,
        cursor: &mut TreeCursor<'_>,
        scope: Option<usize>,
        is_root_block: bool,
        depth: usize,
    ) {
        if depth > MAX_DEPTH {
            self.exact.record_subtree(cursor, self.text.as_bytes(), self.table);
            self.out.push("...");
            return;
        }
        let node = cursor.node();
        let kind_id = node.kind_id();
        let flags = self.table.flags(kind_id);
        if flags & SPECIAL_FLAGS != 0 && self.emit_special(cursor, node, scope, is_root_block, depth, flags) {
            return;
        }
        self.emit_generic(cursor, node, kind_id, flags, scope, depth);
    }

    fn emit_special(
        &mut self,
        cursor: &mut TreeCursor<'_>,
        node: Node<'_>,
        scope: Option<usize>,
        is_root_block: bool,
        depth: usize,
        flags: u32,
    ) -> bool {
        self.emit_leaf(node, scope, flags) || self.emit_compound(cursor, scope, is_root_block, depth, flags)
    }

    fn emit_leaf(&mut self, node: Node<'_>, scope: Option<usize>, flags: u32) -> bool {
        if flags & KIND_COMMENT != 0 {
            return true;
        }
        if flags & KIND_IDENTIFIER != 0 {
            self.exact.record_leaf(node, self.text.as_bytes(), self.table);
            self.emit_identifier(node, scope);
        } else if flags & KIND_SHORTHAND != 0 {
            self.exact.record_leaf(node, self.text.as_bytes(), self.table);
            self.emit_shorthand(node, "pair", scope);
        } else if flags & KIND_SHORTHAND_PATTERN != 0 {
            self.exact.record_leaf(node, self.text.as_bytes(), self.table);
            self.emit_shorthand(node, "pair_pattern", scope);
        } else {
            return false;
        }
        true
    }

    fn emit_compound(
        &mut self,
        cursor: &mut TreeCursor<'_>,
        scope: Option<usize>,
        is_root_block: bool,
        depth: usize,
        flags: u32,
    ) -> bool {
        if flags & KIND_JSX_ELEMENT != 0 {
            self.emit_jsx(cursor, scope, depth);
        } else if flags & KIND_CATCH != 0 {
            self.emit_catch(cursor, scope, depth);
        } else if flags & KIND_FOR_LOOP != 0 {
            self.emit_for_loop(cursor, scope, depth);
        } else if flags & KIND_FUNCTION != 0 {
            let was = self.exact.suspend_and_record(cursor, self.text.as_bytes(), self.table);
            self.emit_nested_function(cursor.node(), scope, depth);
            self.exact.restore(was);
        } else if flags & KIND_CLASS != 0 {
            let was = self.exact.suspend_and_record(cursor, self.text.as_bytes(), self.table);
            self.emit_class(cursor, scope, depth);
            self.exact.restore(was);
        } else if flags & KIND_BLOCK != 0 && !is_root_block && scope.is_some() {
            self.emit_block(cursor, scope, depth);
        } else {
            return false;
        }
        true
    }
}

#[cfg(test)]
#[path = "fusion_tests.rs"]
mod fusion_tests;
