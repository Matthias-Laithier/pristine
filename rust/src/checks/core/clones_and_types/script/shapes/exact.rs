use std::cell::RefCell;

use sha2::{Digest, Sha256};
use tree_sitter::{Node, TreeCursor};

use super::super::super::structural::hex_digest;
use super::build::{ShapeTable, TagRef};
use super::len_tag;

struct Frame<'a> {
    node: Node<'a>,
    cursor: TreeCursor<'a>,
    mark: usize,
    started: bool,
}

impl<'a> Frame<'a> {
    fn new(node: Node<'a>, mark: usize) -> Self {
        Self {
            node,
            cursor: node.walk(),
            mark,
            started: false,
        }
    }
}

type SpanKey = ((u32, u32), String);

thread_local! {
    static EXACT_KEYS: RefCell<Option<(usize, u64, Vec<SpanKey>)>> = const { RefCell::new(None) };
}

pub fn serialize_body_key(body: Node<'_>, content: &[u8], table: &ShapeTable) -> String {
    let mut hasher = Sha256::new();
    serialize_into(&mut hasher, body, content, table);
    hex_digest(&hasher.finalize())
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

fn serialize_into(sink: &mut Sha256, body: Node<'_>, content: &[u8], table: &ShapeTable) -> usize {
    let mut written = 0usize;
    put(sink, &mut written, table.statement_tag());
    let mut frames = vec![Frame::new(body, written)];
    while !frames.is_empty() {
        step(sink, &mut written, &mut frames, content, table);
    }
    written
}

fn step(sink: &mut Sha256, written: &mut usize, frames: &mut Vec<Frame<'_>>, content: &[u8], table: &ShapeTable) {
    let Some(last) = frames.len().checked_sub(1) else {
        return;
    };
    if !advance(&mut frames[last]) {
        close(sink, written, frames, content);
        return;
    }
    let child = frames[last].cursor.node();
    let Some(reference) = table.child_tag(child.kind_id() as usize) else {
        return;
    };
    put(sink, written, table.tag(reference));
    match reference {
        TagRef::Fixed(_) => {}
        TagRef::Leaf(_) => {
            append_raw(sink, written, child, content);
            put(sink, written, b")");
        }
        TagRef::Branch(_) => frames.push(Frame::new(child, *written)),
    }
}

fn advance(frame: &mut Frame<'_>) -> bool {
    if frame.started {
        return frame.cursor.goto_next_sibling();
    }
    frame.started = true;
    frame.cursor.goto_first_child()
}

fn close(sink: &mut Sha256, written: &mut usize, frames: &mut Vec<Frame<'_>>, content: &[u8]) {
    let Some(done) = frames.pop() else {
        return;
    };
    if *written == done.mark {
        append_raw(sink, written, done.node, content);
    }
    put(sink, written, b")");
}

fn put(sink: &mut Sha256, written: &mut usize, bytes: &[u8]) {
    sink.update(bytes);
    *written += bytes.len();
}

fn append_raw(sink: &mut Sha256, written: &mut usize, node: Node<'_>, content: &[u8]) {
    let length = node.end_byte().saturating_sub(node.start_byte());
    put(sink, written, &len_tag(length));
    if let Some(slice) = content.get(node.byte_range()) {
        put(sink, written, slice);
    }
}
