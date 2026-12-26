use tree_sitter::{Node, TreeCursor};

use super::super::node_str;
use super::super::shapes::KIND_LEAF;
use super::ScriptEmitter;

impl<'a> ScriptEmitter<'a> {
    pub(super) fn emit_generic(
        &mut self,
        cursor: &mut TreeCursor<'_>,
        node: Node<'_>,
        kind_id: u16,
        flags: u32,
        scope: Option<usize>,
        depth: usize,
    ) {
        let kind = self.table.kind_name(kind_id);
        let exact_mark = self
            .exact
            .begin_generic(node, kind_id, self.text.as_bytes(), self.table);
        if flags & KIND_LEAF != 0 || !cursor.goto_first_child() {
            self.out.pieces(&["(", kind, ":", node_str(self.text, node), ")"]);
            self.exact.end_branch(exact_mark, node, self.text.as_bytes());
            return;
        }
        self.emit_generic_children(cursor, node, kind, scope, depth, exact_mark);
    }

    fn emit_generic_children(
        &mut self,
        cursor: &mut TreeCursor<'_>,
        node: Node<'_>,
        kind: &str,
        scope: Option<usize>,
        depth: usize,
        exact_mark: Option<usize>,
    ) {
        let mark = self.out.mark();
        self.out.pieces(&["(", kind]);
        let was_active = if exact_mark.is_none() {
            self.exact.suspend()
        } else {
            self.exact.is_active()
        };
        let emitted = self.emit_siblings(cursor, scope, depth);
        self.exact.restore(was_active);
        self.exact.end_branch(exact_mark, node, self.text.as_bytes());
        if emitted {
            self.out.push(")");
            return;
        }
        self.out.rollback(mark);
        self.out.pieces(&["(", kind, ":", node_str(self.text, node), ")"]);
    }
}
