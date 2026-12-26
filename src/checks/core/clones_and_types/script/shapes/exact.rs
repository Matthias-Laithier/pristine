use std::cell::RefCell;

use tree_sitter::{Node, TreeCursor};

use super::super::super::structural::hex_digest;
use super::build::{Complexity, ShapeTable};
use super::{ChildTag, KIND_BOUNDARY, KIND_CONTROL_FLOW, KIND_STATEMENT, len_tag};

struct Scratch {
    buf: Vec<u8>,
    marks: Vec<(usize, bool)>,
}

thread_local! {
    static SCRATCH: RefCell<Scratch> = const {
        RefCell::new(Scratch {
            buf: Vec::new(),
            marks: Vec::new(),
        })
    };
}

struct Serializer<'a> {
    buf: &'a mut Vec<u8>,
    content: &'a [u8],
    table: &'a ShapeTable,
    marks: &'a mut Vec<(usize, bool)>,
    complexity: Complexity,
}

pub fn serialize_body_key(body: Node<'_>, content: &[u8], table: &ShapeTable) -> String {
    serialize_body_key_with_complexity(body, content, table).0
}

pub fn serialize_body_key_with_complexity(body: Node<'_>, content: &[u8], table: &ShapeTable) -> (String, bool) {
    SCRATCH.with(|cell| {
        let mut scratch = cell.borrow_mut();
        let Scratch { buf, marks } = &mut *scratch;
        buf.clear();
        marks.clear();
        let qualified = serialize_into(buf, marks, body, content, table);
        (hex_digest(blake3::hash(buf).as_bytes()), qualified)
    })
}

fn serialize_into(
    buf: &mut Vec<u8>,
    marks: &mut Vec<(usize, bool)>,
    body: Node<'_>,
    content: &[u8],
    table: &ShapeTable,
) -> bool {
    buf.extend_from_slice(table.statement_tag());
    let root_mark = buf.len();
    let mut cursor = body.walk();
    if !cursor.goto_first_child() {
        append_raw(buf, body, content);
        buf.push(b')');
        return false;
    }
    marks.push((root_mark, false));
    let complexity = Complexity::default();
    let mut state = Serializer {
        buf,
        content,
        table,
        marks,
        complexity,
    };
    state.run(&mut cursor)
}

pub(in super::super) fn serialize_child_into(
    buf: &mut Vec<u8>,
    marks: &mut Vec<(usize, bool)>,
    complexity: &mut Complexity,
    cursor: &mut TreeCursor<'_>,
    content: &[u8],
    table: &ShapeTable,
) {
    let mut state = Serializer {
        buf,
        content,
        table,
        marks,
        complexity: std::mem::take(complexity),
    };
    let start_depth = state.marks.len();
    if state.visit_child(cursor) {
        state.run_until_depth(cursor, start_depth);
    }
    *complexity = state.complexity;
}

impl Serializer<'_> {
    fn run(&mut self, cursor: &mut TreeCursor<'_>) -> bool {
        self.run_until_depth(cursor, 0);
        self.complexity.qualified()
    }

    fn run_until_depth(&mut self, cursor: &mut TreeCursor<'_>, start_depth: usize) {
        loop {
            if self.visit_child(cursor) {
                continue;
            }
            if !self.advance_or_close(cursor, start_depth) {
                return;
            }
        }
    }
    fn visit_child(&mut self, cursor: &mut TreeCursor<'_>) -> bool {
        let child = cursor.node();
        let kind_id = child.kind_id();
        match self.table.child_tag(kind_id as usize) {
            ChildTag::None => false,
            ChildTag::Fixed(tag) => {
                self.buf.extend_from_slice(tag);
                false
            }
            ChildTag::Leaf(tag) => {
                self.buf.extend_from_slice(tag);
                append_raw(self.buf, child, self.content);
                self.buf.push(b')');
                false
            }
            ChildTag::Branch(tag) => {
                self.buf.extend_from_slice(tag);
                self.enter_branch(cursor, child, kind_id)
            }
        }
    }

    fn enter_branch(&mut self, cursor: &mut TreeCursor<'_>, node: Node<'_>, kind_id: u16) -> bool {
        let flags = self.table.flags(kind_id);
        if flags & (KIND_STATEMENT | KIND_CONTROL_FLOW) != 0 && node.is_named() {
            self.complexity.record(flags);
        }
        let mark = self.buf.len();
        if cursor.goto_first_child() {
            let is_boundary = flags & KIND_BOUNDARY != 0;
            if is_boundary {
                self.complexity.boundary_depth += 1;
            }
            self.marks.push((mark, is_boundary));
            return true;
        }
        append_raw(self.buf, node, self.content);
        self.buf.push(b')');
        false
    }

    fn advance_or_close(&mut self, cursor: &mut TreeCursor<'_>, start_depth: usize) -> bool {
        loop {
            if cursor.goto_next_sibling() {
                return true;
            }
            if self.marks.len() <= start_depth {
                return false;
            }
            let Some((mark, is_boundary)) = self.marks.pop() else {
                return false;
            };
            if is_boundary {
                self.complexity.boundary_depth -= 1;
            }
            cursor.goto_parent();
            if self.buf.len() == mark {
                append_raw(self.buf, cursor.node(), self.content);
            }
            self.buf.push(b')');
            if self.marks.len() <= start_depth {
                return false;
            }
        }
    }
}

pub(in super::super) fn append_raw(buf: &mut Vec<u8>, node: Node<'_>, content: &[u8]) {
    let start = node.start_byte();
    let end = node.end_byte();
    buf.extend_from_slice(&len_tag(end.saturating_sub(start)));
    if let Some(slice) = content.get(start..end) {
        buf.extend_from_slice(slice);
    }
}

#[cfg(test)]
#[path = "exact_tests.rs"]
mod tests;
