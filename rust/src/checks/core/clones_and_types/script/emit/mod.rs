mod blocks;

use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::{Node, TreeCursor};

use super::super::structural::{Binding, Scopes, Slot, Tokens, slot_for};
use super::node_str;
use super::shapes::{
    KIND_BLOCK, KIND_CATCH, KIND_CLASS, KIND_COMMENT, KIND_FOR_LOOP, KIND_FUNCTION, KIND_IDENTIFIER, KIND_JSX_ELEMENT,
    KIND_SHORTHAND, KIND_SHORTHAND_PATTERN, ShapeTable,
};

const MAX_DEPTH: usize = 2000;

pub(super) struct ScriptScopeData<'a> {
    params: FxHashMap<&'a str, usize>,
    locals_pool: FxHashSet<&'a str>,
    parent: Option<usize>,
    assigned: FxHashMap<&'a str, usize>,
}

pub struct ScriptEmitter<'a> {
    pub(super) content: &'a [u8],
    pub(super) table: &'static ShapeTable,
    pub(super) scopes: Vec<ScriptScopeData<'a>>,
    pub(super) out: Tokens,
    pub(super) used: Vec<&'a str>,
    pub(super) seen: FxHashSet<Slot>,
}

impl<'a> Scopes<'a> for ScriptEmitter<'a> {
    fn binding(&self, scope: usize, name: &'a str) -> Option<Binding> {
        let data = self.scopes.get(scope)?;
        if let Some(index) = data.params.get(name) {
            return Some(Binding::Parameter(*index));
        }
        data.locals_pool.contains(name).then_some(Binding::Local)
    }

    fn local_index(&mut self, scope: usize, name: &'a str) -> Option<usize> {
        let entry = self.scopes.get_mut(scope)?;
        if let Some(index) = entry.assigned.get(name) {
            return Some(*index);
        }
        let index = entry.assigned.len();
        entry.assigned.insert(name, index);
        Some(index)
    }

    fn parent(&self, scope: usize) -> Option<usize> {
        self.scopes.get(scope)?.parent
    }
}

impl<'a> ScriptEmitter<'a> {
    pub fn new(content: &'a [u8], table: &'static ShapeTable, header: &str, capacity: usize) -> Self {
        let mut out = Tokens::with_capacity(capacity);
        out.push(header);
        Self {
            content,
            table,
            scopes: Vec::new(),
            out,
            used: Vec::new(),
            seen: FxHashSet::default(),
        }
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
        let raw = node_str(self.content, node);
        self.emit_value(raw, scope);
    }

    fn emit_shorthand(&mut self, node: Node<'_>, pair_kind: &str, scope: Option<usize>) {
        let raw = node_str(self.content, node);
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
            self.out.push("...");
            return;
        }
        if self.emit_special(cursor, scope, is_root_block, depth) {
            return;
        }
        self.emit_generic(cursor, scope, depth);
    }

    fn emit_special(
        &mut self,
        cursor: &mut TreeCursor<'_>,
        scope: Option<usize>,
        is_root_block: bool,
        depth: usize,
    ) -> bool {
        let node = cursor.node();
        let flags = self.table.flags(node.kind_id());
        self.emit_leaf(node, scope, flags) || self.emit_compound(cursor, scope, is_root_block, depth, flags)
    }

    fn emit_leaf(&mut self, node: Node<'_>, scope: Option<usize>, flags: u32) -> bool {
        if flags & KIND_COMMENT != 0 {
            true
        } else if flags & KIND_IDENTIFIER != 0 {
            self.emit_identifier(node, scope);
            true
        } else if flags & KIND_SHORTHAND != 0 {
            self.emit_shorthand(node, "pair", scope);
            true
        } else if flags & KIND_SHORTHAND_PATTERN != 0 {
            self.emit_shorthand(node, "pair_pattern", scope);
            true
        } else {
            false
        }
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
            self.emit_nested_function(cursor.node(), scope, depth);
        } else if flags & KIND_CLASS != 0 {
            self.emit_class(cursor, scope, depth);
        } else if flags & KIND_BLOCK != 0 && !is_root_block && scope.is_some() {
            self.emit_block(cursor, scope, depth);
        } else {
            return false;
        }
        true
    }
}
