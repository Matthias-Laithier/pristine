use std::cell::RefCell;

use tree_sitter::{Node, Tree, TreeCursor};

const CURSOR_STACK_LIMIT: usize = 128;

thread_local! {
    static REF_SCRATCH: RefCell<Vec<NodeRef>> = const { RefCell::new(Vec::new()) };
}

#[derive(Debug, Clone, Copy, Default)]
pub struct NodeRef {
    pub start: u32,
    pub end: u32,
    pub id: usize,
    pub preorder: u32,
}

#[inline]
fn resolve_node_ref<'a>(root: Node<'a>, reference: NodeRef) -> Option<Node<'a>> {
    let mut current = root.named_descendant_for_byte_range(reference.start as usize, reference.end as usize)?;
    loop {
        if current.id() == reference.id {
            return Some(current);
        }
        current = current.parent()?;
    }
}

#[inline]
fn node_containing_end(node: Node<'_>, reference: NodeRef) -> Option<usize> {
    let end = node.end_byte();
    (end >= reference.end as usize && node.start_byte() <= reference.start as usize).then_some(end)
}

fn advance_container<'a>(cursor: &mut TreeCursor<'a>, depth: &mut usize) -> Option<Node<'a>> {
    if cursor.goto_next_sibling() {
        return Some(cursor.node());
    }
    if !cursor.goto_parent() {
        return None;
    }
    *depth -= 1;
    Some(cursor.node())
}

fn climb_to_container<'a>(
    cursor: &mut TreeCursor<'a>,
    end_stack: &mut [usize; CURSOR_STACK_LIMIT],
    depth: &mut usize,
    reference: NodeRef,
) -> Option<Node<'a>> {
    let target_end = reference.end as usize;
    let mut moved = false;
    while *depth >= 2 && end_stack[*depth - 2] < target_end {
        if !cursor.goto_parent() {
            return None;
        }
        *depth -= 1;
        moved = true;
    }
    let mut current = if moved {
        cursor.node()
    } else {
        advance_container(cursor, depth)?
    };
    loop {
        if let Some(end) = node_containing_end(current, reference) {
            end_stack[*depth - 1] = end;
            return Some(current);
        }
        current = advance_container(cursor, depth)?;
    }
}

fn advance_to_containing_sibling<'a>(cursor: &mut TreeCursor<'a>, reference: NodeRef) -> Option<(Node<'a>, usize)> {
    let mut current = cursor.node();
    loop {
        if let Some(end) = node_containing_end(current, reference) {
            return Some((current, end));
        }
        if !cursor.goto_next_sibling() {
            return None;
        }
        current = cursor.node();
    }
}

fn descend_to_ref<'a>(
    cursor: &mut TreeCursor<'a>,
    end_stack: &mut [usize; CURSOR_STACK_LIMIT],
    depth: &mut usize,
    mut current: Node<'a>,
    reference: NodeRef,
) -> Option<Node<'a>> {
    let target_start = reference.start as usize;
    while current.id() != reference.id {
        cursor.goto_first_child_for_byte(target_start)?;
        let (next, end) = advance_to_containing_sibling(cursor, reference)?;
        if *depth >= CURSOR_STACK_LIMIT {
            return None;
        }
        end_stack[*depth] = end;
        *depth += 1;
        current = next;
    }
    Some(current)
}

fn move_cursor_to_ref<'a>(
    cursor: &mut TreeCursor<'a>,
    end_stack: &mut [usize; CURSOR_STACK_LIMIT],
    depth: &mut usize,
    current: &mut (Node<'a>, usize, usize),
    reference: NodeRef,
) -> Option<Node<'a>> {
    let contains = current.2 >= reference.end as usize && current.1 <= reference.start as usize;
    let node = if contains {
        current.0
    } else {
        climb_to_container(cursor, end_stack, depth, reference)?
    };
    let found = descend_to_ref(cursor, end_stack, depth, node, reference)?;
    *current = (found, reference.start as usize, reference.end as usize);
    Some(found)
}

pub(crate) fn resolve_preorder_refs<'a>(tree: &'a Tree, refs: &[NodeRef]) -> Option<Vec<Node<'a>>> {
    let root = tree.root_node();
    if refs.len() <= 2 {
        return refs
            .iter()
            .map(|&reference| resolve_node_ref(root, reference))
            .collect();
    }
    let root_end = root.end_byte();
    let mut cursor = tree.walk();
    let mut end_stack = [0usize; CURSOR_STACK_LIMIT];
    end_stack[0] = root_end;
    let mut depth = 1usize;
    let mut current = (root, 0usize, root_end);
    let mut out = Vec::with_capacity(refs.len());
    for &reference in refs {
        if let Some(found) = move_cursor_to_ref(&mut cursor, &mut end_stack, &mut depth, &mut current, reference) {
            out.push(found);
            continue;
        }
        out.push(resolve_node_ref(root, reference)?);
        cursor.reset(root);
        current = (root, 0, root_end);
        end_stack[0] = root_end;
        depth = 1;
    }
    Some(out)
}

fn merge_two_sorted(out: &mut Vec<NodeRef>, left: &[NodeRef], right: &[NodeRef]) {
    let (mut i, mut j) = (0usize, 0usize);
    while i < left.len() && j < right.len() {
        let take_left = left[i].preorder <= right[j].preorder;
        out.push(if take_left { left[i] } else { right[j] });
        i += usize::from(take_left);
        j += usize::from(!take_left);
    }
    out.extend_from_slice(&left[i..]);
    out.extend_from_slice(&right[j..]);
}

fn fill_merged_refs<'b>(out: &mut Vec<NodeRef>, slices: impl IntoIterator<Item = &'b [NodeRef]>) {
    let mut iter = slices.into_iter().filter(|slice| !slice.is_empty());
    match (iter.next(), iter.next(), iter.next()) {
        (None, _, _) => {}
        (Some(first), None, _) => out.extend_from_slice(first),
        (Some(first), Some(second), None) => merge_two_sorted(out, first, second),
        (Some(first), Some(second), Some(third)) => {
            out.extend_from_slice(first);
            out.extend_from_slice(second);
            out.extend_from_slice(third);
            iter.for_each(|slice| out.extend_from_slice(slice));
            out.sort_unstable_by_key(|reference| reference.preorder);
        }
    }
}

pub(crate) fn resolve_merged_refs<'a, 'b>(
    tree: &'a Tree,
    slices: impl IntoIterator<Item = &'b [NodeRef]>,
    capacity: usize,
) -> Option<Vec<Node<'a>>> {
    REF_SCRATCH.with(|cell| {
        let mut refs = cell.borrow_mut();
        refs.clear();
        refs.reserve(capacity);
        fill_merged_refs(&mut refs, slices);
        resolve_preorder_refs(tree, &refs)
    })
}
