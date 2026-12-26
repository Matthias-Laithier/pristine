use tree_sitter::TreeCursor;

use crate::syntax::fields::child_by_field_id;

use super::super::node_str;
use super::super::shapes::KIND_IGNORED;
use super::ScriptEmitter;

impl<'a> ScriptEmitter<'a> {
    pub(super) fn emit_jsx(&mut self, cursor: &mut TreeCursor<'_>, scope: Option<usize>, depth: usize) {
        let node = cursor.node();
        let exact_mark = self.exact.begin_branch(node, node.kind_id(), self.table);
        let name_id = child_by_field_id(node, self.table.field_name).map(|name| name.id());
        self.out.pieces(&["(", self.table.kind_name(node.kind_id())]);
        if !cursor.goto_first_child() {
            self.out.push(")");
            self.exact.end_branch(exact_mark, node, self.text.as_bytes());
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
        self.exact.end_branch(exact_mark, node, self.text.as_bytes());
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
            self.exact.record_subtree(cursor, self.text.as_bytes(), self.table);
            let tag = node_str(self.text, child);
            self.out.pieces(&["(jsx_tag:", tag, ")"]);
            return;
        }
        self.emit_at(cursor, scope, false, depth + 1);
    }
}
