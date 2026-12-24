use std::cell::RefCell;

use tree_sitter::{Node, TreeCursor};

use super::splat::advance;

pub use super::splat::resolve::NodeRef;
pub(crate) use super::splat::resolve::{resolve_merged_refs, resolve_preorder_refs};

thread_local! {
    static WALK_SCRATCH: RefCell<Vec<(u16, NodeRef)>> = const { RefCell::new(Vec::new()) };
    static NEXT_SCRATCH: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
}

pub(crate) fn build_csr_index(cursor: &mut TreeCursor<'_>, kind_count: usize) -> (Vec<u32>, Vec<NodeRef>) {
    WALK_SCRATCH.with(|cell| {
        let mut entries = cell.borrow_mut();
        entries.clear();
        let mut offsets = vec![0u32; kind_count + 1];
        collect_entries(cursor, &mut entries, &mut offsets);
        group_by_kind(&entries, offsets, kind_count)
    })
}

fn record_named_entry(node: Node<'_>, preorder: &mut u32, entries: &mut Vec<(u16, NodeRef)>, offsets: &mut [u32]) {
    let kind = node.kind_id();
    if let Some(count) = offsets.get_mut(kind as usize + 1) {
        *count += 1;
    }
    entries.push((kind, entry(node, *preorder)));
    *preorder += 1;
}

fn collect_entries(cursor: &mut TreeCursor<'_>, entries: &mut Vec<(u16, NodeRef)>, offsets: &mut [u32]) {
    let mut preorder = 0u32;
    loop {
        let node = cursor.node();
        if node.is_named() {
            record_named_entry(node, &mut preorder, entries, offsets);
        }
        if !advance(cursor) {
            return;
        }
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
