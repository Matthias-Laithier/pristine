use std::cell::RefCell;

use tree_sitter::{Node, TreeCursor};

use super::super::super::structural::hex_digest;
use super::build::{ShapeTable, TagRef};
use super::len_tag;

type SpanKey = ((u32, u32), String);

thread_local! {
    static EXACT_KEYS: RefCell<Option<(usize, u64, Vec<SpanKey>)>> = const { RefCell::new(None) };
    static SERIALIZE_BUF: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

pub fn serialize_body_key(body: Node<'_>, content: &[u8], table: &ShapeTable) -> String {
    SERIALIZE_BUF.with(|cell| {
        let mut buf = cell.borrow_mut();
        buf.clear();
        serialize_into(&mut buf, body, content, table);
        hex_digest(blake3::hash(&buf).as_bytes())
    })
}

pub fn content_fingerprint(content: &[u8]) -> u64 {
    blake3::hash(content).as_bytes()[..8]
        .try_into()
        .map(u64::from_le_bytes)
        .unwrap_or_default()
}

pub fn remember_exact_key(table: &ShapeTable, fingerprint: u64, span: (u32, u32), key: String) {
    let address = std::ptr::from_ref(table) as usize;
    EXACT_KEYS.with(|cache| {
        let mut cache = cache.borrow_mut();
        let entry = cache.get_or_insert_with(|| (address, fingerprint, Vec::new()));
        if entry.0 != address || entry.1 != fingerprint {
            *entry = (address, fingerprint, Vec::new());
        }
        entry.2.push((span, key));
    });
}

pub fn exact_body_key(body: Node<'_>, content: &[u8], table: &ShapeTable, fingerprint: u64) -> String {
    let span = (body.start_byte() as u32, body.end_byte() as u32);
    let address = std::ptr::from_ref(table) as usize;
    let cached = EXACT_KEYS.with(|cache| {
        let cache = cache.borrow();
        let (cached_table, cached_fingerprint, keys) = cache.as_ref()?;
        if *cached_table != address || *cached_fingerprint != fingerprint {
            return None;
        }
        keys.iter()
            .find(|(cached_span, _)| *cached_span == span)
            .map(|(_, key)| key.clone())
    });
    cached.unwrap_or_else(|| serialize_body_key(body, content, table))
}

fn serialize_into(buf: &mut Vec<u8>, body: Node<'_>, content: &[u8], table: &ShapeTable) {
    buf.extend_from_slice(table.statement_tag());
    let root_mark = buf.len();
    let mut cursor = body.walk();
    if !cursor.goto_first_child() {
        append_raw(buf, body, content);
        buf.push(b')');
        return;
    }
    let mut marks = vec![root_mark];
    loop {
        if visit_child(&mut cursor, &mut marks, buf, content, table) {
            continue;
        }
        if !advance_or_close(&mut cursor, &mut marks, buf, content) {
            return;
        }
    }
}

fn visit_child(
    cursor: &mut TreeCursor<'_>,
    marks: &mut Vec<usize>,
    buf: &mut Vec<u8>,
    content: &[u8],
    table: &ShapeTable,
) -> bool {
    let child = cursor.node();
    let Some(reference) = table.child_tag(child.kind_id() as usize) else {
        return false;
    };
    buf.extend_from_slice(table.tag(reference));
    match reference {
        TagRef::Fixed(_) => false,
        TagRef::Leaf(_) => {
            append_raw(buf, child, content);
            buf.push(b')');
            false
        }
        TagRef::Branch(_) => enter_branch(cursor, marks, buf, content, child),
    }
}

fn enter_branch(
    cursor: &mut TreeCursor<'_>,
    marks: &mut Vec<usize>,
    buf: &mut Vec<u8>,
    content: &[u8],
    node: Node<'_>,
) -> bool {
    let mark = buf.len();
    if cursor.goto_first_child() {
        marks.push(mark);
        return true;
    }
    append_raw(buf, node, content);
    buf.push(b')');
    false
}

fn advance_or_close(cursor: &mut TreeCursor<'_>, marks: &mut Vec<usize>, buf: &mut Vec<u8>, content: &[u8]) -> bool {
    loop {
        if cursor.goto_next_sibling() {
            return true;
        }
        let Some(mark) = marks.pop() else {
            return false;
        };
        cursor.goto_parent();
        if buf.len() == mark {
            append_raw(buf, cursor.node(), content);
        }
        buf.push(b')');
        if marks.is_empty() {
            return false;
        }
    }
}

fn append_raw(buf: &mut Vec<u8>, node: Node<'_>, content: &[u8]) {
    let length = node.end_byte().saturating_sub(node.start_byte());
    buf.extend_from_slice(&len_tag(length));
    if let Some(slice) = content.get(node.byte_range()) {
        buf.extend_from_slice(slice);
    }
}
