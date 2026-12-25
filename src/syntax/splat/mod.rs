use super::kinds::named_id_for_ts;
use tree_sitter::{Language as TsLanguage, Node, TreeCursor};

mod python;
pub(crate) mod resolve;

pub(crate) use python::normalized_python_splat_bytes;

const BITSET_WORDS: usize = 8;
const BITSET_LIMIT: usize = BITSET_WORDS * 64;

pub(crate) struct KindSet {
    bits: [u64; BITSET_WORDS],
    overflow: Vec<u16>,
    empty: bool,
}

impl KindSet {
    pub(crate) fn from_kinds(language: &TsLanguage, kinds: &[&str]) -> Self {
        let mut set = Self {
            bits: [0u64; BITSET_WORDS],
            overflow: Vec::new(),
            empty: true,
        };
        for &kind in kinds {
            let id = named_id_for_ts(language, kind);
            if id != 0 {
                set.insert(id);
            }
        }
        set
    }

    pub(crate) fn from_ids(ids: &[u16]) -> Self {
        let mut set = Self {
            bits: [0u64; BITSET_WORDS],
            overflow: Vec::new(),
            empty: true,
        };
        for &id in ids {
            if id != 0 {
                set.insert(id);
            }
        }
        set
    }

    #[inline]
    fn insert(&mut self, id: u16) {
        self.empty = false;
        let idx = id as usize;
        if idx < BITSET_LIMIT {
            self.bits[idx >> 6] |= 1u64 << (idx & 63);
        } else if !self.overflow.contains(&id) {
            self.overflow.push(id);
        }
    }

    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.empty
    }

    #[inline]
    pub(crate) fn contains(&self, id: u16) -> bool {
        let idx = id as usize;
        if idx < BITSET_LIMIT {
            (self.bits[idx >> 6] & (1u64 << (idx & 63))) != 0
        } else {
            self.overflow.contains(&id)
        }
    }
}

#[inline]
pub(crate) fn next_sibling_or_up(cursor: &mut TreeCursor<'_>) -> bool {
    while !cursor.goto_next_sibling() {
        if !cursor.goto_parent() {
            return false;
        }
    }
    true
}

#[inline]
pub(crate) fn next_bounded(cursor: &mut TreeCursor<'_>, depth: &mut usize, min_depth: usize) -> bool {
    while !cursor.goto_next_sibling() {
        if *depth <= min_depth || !cursor.goto_parent() {
            return false;
        }
        *depth -= 1;
    }
    true
}

#[inline]
pub(crate) fn advance(cursor: &mut TreeCursor<'_>) -> bool {
    if cursor.goto_first_child() {
        return true;
    }
    next_sibling_or_up(cursor)
}

pub(crate) fn collect_named<'a>(cursor: &mut TreeCursor<'a>, keep: impl Fn(u16) -> bool, out: &mut Vec<Node<'a>>) {
    loop {
        let node = cursor.node();
        if node.is_named() && keep(node.kind_id()) {
            out.push(node);
        }
        if !advance(cursor) {
            return;
        }
    }
}

pub(crate) fn collect_matching_ids<'a>(cursor: &mut TreeCursor<'a>, ids: &[u16], out: &mut Vec<Node<'a>>) {
    match ids {
        [] => {}
        &[target] => collect_named(cursor, |kind| kind == target, out),
        &[first, second] => collect_named(cursor, |kind| kind == first || kind == second, out),
        _ => {
            let set = KindSet::from_ids(ids);
            collect_named(cursor, |kind| set.contains(kind), out);
        }
    }
}

pub(crate) fn named_subtree<'a>(node: Node<'a>) -> Vec<Node<'a>> {
    if node.child_count() == 0 {
        return if node.is_named() { vec![node] } else { Vec::new() };
    }
    let mut out = Vec::new();
    let mut cursor = node.walk();
    collect_named(&mut cursor, |_| true, &mut out);
    out
}

pub(crate) fn named_children_with_cursor<'a>(node: Node<'a>, cursor: &mut TreeCursor<'a>) -> Vec<Node<'a>> {
    let count = node.named_child_count();
    if count == 0 {
        return Vec::new();
    }
    if count == 1 {
        return node.named_child(0).into_iter().collect();
    }
    cursor.reset(node);
    collect_cursor_named_children(cursor, count)
}

fn collect_cursor_named_children<'a>(cursor: &mut TreeCursor<'a>, count: usize) -> Vec<Node<'a>> {
    let mut out = Vec::with_capacity(count);
    if !cursor.goto_first_child() {
        return out;
    }
    loop {
        let child = cursor.node();
        if child.is_named() {
            out.push(child);
        }
        if !cursor.goto_next_sibling() {
            return out;
        }
    }
}

pub(crate) fn named_children<'a>(node: Node<'a>) -> Vec<Node<'a>> {
    let count = node.named_child_count();
    if count == 0 {
        return Vec::new();
    }
    if count == 1 {
        return node.named_child(0).into_iter().collect();
    }
    let mut cursor = node.walk();
    collect_cursor_named_children(&mut cursor, count)
}

pub(crate) fn for_each_named_child<'a>(node: Node<'a>, mut visit: impl FnMut(Node<'a>)) {
    let mut cursor = node.walk();
    if !cursor.goto_first_child() {
        return;
    }
    loop {
        let child = cursor.node();
        if child.is_named() {
            visit(child);
        }
        if !cursor.goto_next_sibling() {
            return;
        }
    }
}

pub(crate) fn children_by_field<'a>(node: Node<'a>, field: &str) -> Vec<Node<'a>> {
    if node.child_count() == 0 {
        return Vec::new();
    }
    let mut cursor = node.walk();
    node.children_by_field_name(field, &mut cursor).collect()
}
