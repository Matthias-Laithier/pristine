use std::cell::RefCell;

use tree_sitter::{Node, TreeCursor};

use super::kinds::{KindTable, kind_table_for_ts};
use super::splat::{advance, next_sibling_or_up};

pub use super::splat::resolve::NodeRef;
pub(crate) use super::splat::resolve::{resolve_merged_refs, resolve_preorder_refs};

thread_local! {
    static WALK_SCRATCH: RefCell<Vec<(u16, NodeRef)>> = const { RefCell::new(Vec::new()) };
    static NEXT_SCRATCH: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
}

pub(crate) struct CsrBuilder<'a> {
    entries: &'a mut Vec<(u16, NodeRef)>,
    offsets: Vec<u32>,
    kind_count: usize,
    preorder: u32,
}

impl CsrBuilder<'_> {
    #[inline]
    pub(crate) fn push(&mut self, node: Node<'_>, kind: u16) {
        record_named_entry(node, kind, &mut self.preorder, self.entries, &mut self.offsets);
    }

    fn finish(self) -> (Vec<u32>, Vec<NodeRef>) {
        group_by_kind(self.entries, self.offsets, self.kind_count)
    }
}

pub(crate) fn with_csr_builder<R>(
    kind_count: usize,
    f: impl FnOnce(&mut CsrBuilder<'_>) -> R,
) -> (R, (Vec<u32>, Vec<NodeRef>)) {
    let mut entries = WALK_SCRATCH.with(|cell| std::mem::take(&mut *cell.borrow_mut()));
    entries.clear();
    let mut builder = CsrBuilder {
        entries: &mut entries,
        offsets: vec![0u32; kind_count + 1],
        kind_count,
        preorder: 0,
    };
    let output = f(&mut builder);
    let csr = builder.finish();
    WALK_SCRATCH.with(|cell| *cell.borrow_mut() = entries);
    (output, csr)
}

pub(crate) fn walk_named_nodes<'a>(
    cursor: &mut TreeCursor<'a>,
    table: Option<&KindTable>,
    mut on_named: impl FnMut(Node<'a>, u16),
) {
    loop {
        let node = cursor.node();
        let kind = node.kind_id();
        if node.is_named() {
            on_named(node, kind);
        }
        if !advance_or_skip(cursor, table, kind) {
            return;
        }
    }
}

pub(crate) fn build_csr_index(cursor: &mut TreeCursor<'_>, kind_count: usize) -> (Vec<u32>, Vec<NodeRef>) {
    let table = kind_table_for_ts(&cursor.node().language());
    with_csr_builder(kind_count, |builder| {
        walk_named_nodes(cursor, table, |node, kind| builder.push(node, kind));
    })
    .1
}

fn record_named_entry(
    node: Node<'_>,
    kind: u16,
    preorder: &mut u32,
    entries: &mut Vec<(u16, NodeRef)>,
    offsets: &mut [u32],
) {
    if let Some(count) = offsets.get_mut(kind as usize + 1) {
        *count += 1;
    }
    entries.push((kind, entry(node, *preorder)));
    *preorder += 1;
}

fn advance_or_skip(cursor: &mut TreeCursor<'_>, table: Option<&KindTable>, kind: u16) -> bool {
    if table.is_some_and(|t| t.is_leaf(kind)) {
        next_sibling_or_up(cursor)
    } else {
        advance(cursor)
    }
}

fn entry(node: Node<'_>, preorder: u32) -> NodeRef {
    NodeRef {
        start: node.start_byte() as u32,
        end: node.end_byte() as u32,
        id: node.id(),
        preorder,
    }
}

fn group_by_kind(entries: &[(u16, NodeRef)], mut offsets: Vec<u32>, kind_count: usize) -> (Vec<u32>, Vec<NodeRef>) {
    if entries.is_empty() {
        return (offsets, Vec::new());
    }
    for index in 1..=kind_count {
        offsets[index] += offsets[index - 1];
    }
    let mut flat = vec![NodeRef::default(); entries.len()];
    NEXT_SCRATCH.with(|cell| {
        let mut next = cell.borrow_mut();
        next.clear();
        next.extend_from_slice(&offsets);
        for &(kind, node) in entries {
            let slot = &mut next[kind as usize];
            flat[*slot as usize] = node;
            *slot += 1;
        }
    });
    (offsets, flat)
}

pub(crate) fn compute_line_starts(bytes: &[u8]) -> Vec<usize> {
    if bytes.is_empty() {
        return Vec::new();
    }
    let mut starts = Vec::with_capacity(bytes.len() / 32 + 1);
    starts.push(0);
    for position in memchr::memchr_iter(b'\n', bytes) {
        if position + 1 < bytes.len() {
            starts.push(position + 1);
        }
    }
    starts
}
