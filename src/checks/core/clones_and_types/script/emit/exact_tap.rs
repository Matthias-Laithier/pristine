use tree_sitter::{Node, TreeCursor};

use super::super::super::structural::hex_digest;
use super::super::shapes::{
    ChildTag, Complexity, KIND_CONTROL_FLOW, KIND_STATEMENT, ShapeTable, append_raw, serialize_child_into,
};

pub(super) struct ExactTap {
    buf: Vec<u8>,
    marks: Vec<(usize, bool)>,
    complexity: Complexity,
    active: bool,
}

impl ExactTap {
    pub(super) fn new() -> Self {
        Self {
            buf: Vec::new(),
            marks: Vec::new(),
            complexity: Complexity::default(),
            active: false,
        }
    }

    pub(super) fn begin(&mut self) {
        self.buf.clear();
        self.marks.clear();
        self.complexity = Complexity::default();
        self.active = true;
    }

    pub(super) fn finish(&mut self) -> (String, bool) {
        self.active = false;
        (
            hex_digest(blake3::hash(&self.buf).as_bytes()),
            self.complexity.qualified(),
        )
    }

    pub(super) fn is_active(&self) -> bool {
        self.active
    }

    pub(super) fn suspend(&mut self) -> bool {
        std::mem::replace(&mut self.active, false)
    }

    pub(super) fn restore(&mut self, was_active: bool) {
        self.active = was_active;
    }

    pub(super) fn suspend_and_record(
        &mut self,
        cursor: &mut TreeCursor<'_>,
        content: &[u8],
        table: &ShapeTable,
    ) -> bool {
        if !self.active {
            return false;
        }
        serialize_child_into(
            &mut self.buf,
            &mut self.marks,
            &mut self.complexity,
            cursor,
            content,
            table,
        );
        self.active = false;
        true
    }

    pub(super) fn record_subtree(&mut self, cursor: &mut TreeCursor<'_>, content: &[u8], table: &ShapeTable) {
        if self.active {
            serialize_child_into(
                &mut self.buf,
                &mut self.marks,
                &mut self.complexity,
                cursor,
                content,
                table,
            );
        }
    }

    pub(super) fn begin_branch(&mut self, node: Node<'_>, kind_id: u16, table: &ShapeTable) -> Option<usize> {
        if !self.active {
            return None;
        }
        let ChildTag::Branch(tag) = table.child_tag(kind_id as usize) else {
            return None;
        };
        self.buf.extend_from_slice(tag);
        let flags = table.flags(kind_id);
        if flags & (KIND_STATEMENT | KIND_CONTROL_FLOW) != 0 && node.is_named() {
            self.complexity.record(flags);
        }
        Some(self.buf.len())
    }

    pub(super) fn begin_generic(
        &mut self,
        node: Node<'_>,
        kind_id: u16,
        content: &[u8],
        table: &ShapeTable,
    ) -> Option<usize> {
        if !self.active {
            return None;
        }
        if matches!(table.child_tag(kind_id as usize), ChildTag::Branch(_)) {
            return self.begin_branch(node, kind_id, table);
        }
        self.record_leaf(node, content, table);
        None
    }

    pub(super) fn end_branch(&mut self, mark: Option<usize>, node: Node<'_>, content: &[u8]) {
        let Some(mark) = mark else {
            return;
        };
        if self.buf.len() == mark {
            append_raw(&mut self.buf, node, content);
        }
        self.buf.push(b')');
    }

    pub(super) fn record_leaf(&mut self, node: Node<'_>, content: &[u8], table: &ShapeTable) {
        if !self.active {
            return;
        }
        match table.child_tag(node.kind_id() as usize) {
            ChildTag::Leaf(tag) => {
                self.buf.extend_from_slice(tag);
                append_raw(&mut self.buf, node, content);
                self.buf.push(b')');
            }
            ChildTag::Fixed(tag) => self.buf.extend_from_slice(tag),
            ChildTag::None | ChildTag::Branch(_) => {}
        }
    }
}
