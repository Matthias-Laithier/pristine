use std::cell::RefCell;
use std::collections::HashMap;

use tree_sitter::{Node, Tree, TreeCursor};

use super::constants::{Language, kind_id_for};
use super::splat::{advance, collect_matching_ids, named_subtree};

#[derive(Debug, Clone, Copy, Default)]
pub struct NodeRef {
    pub start: u32,
    pub end: u32,
    pub id: usize,
    pub preorder: u32,
}

thread_local! {
    static WALK_SCRATCH: RefCell<Vec<(u16, NodeRef)>> = const { RefCell::new(Vec::new()) };
}

pub(crate) fn build_csr_index(cursor: &mut TreeCursor<'_>, kind_count: usize) -> (Vec<u32>, Vec<NodeRef>) {
    WALK_SCRATCH.with(|cell| {
        let mut entries = cell.borrow_mut();
        entries.clear();
        collect_entries(cursor, &mut entries);
        group_by_kind(&entries, kind_count)
    })
}

fn collect_entries(cursor: &mut TreeCursor<'_>, entries: &mut Vec<(u16, NodeRef)>) {
    let mut preorder = 0u32;
    loop {
        let node = cursor.node();
        if node.is_named() {
            entries.push((node.kind_id(), entry(node, preorder)));
            preorder += 1;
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

fn group_by_kind(entries: &[(u16, NodeRef)], kind_count: usize) -> (Vec<u32>, Vec<NodeRef>) {
    let mut offsets = vec![0u32; kind_count + 1];
    for &(kind, _) in entries {
        offsets[kind as usize + 1] += 1;
    }
    for index in 1..=kind_count {
        offsets[index] += offsets[index - 1];
    }
    let mut next = offsets.clone();
    let mut flat = vec![NodeRef::default(); entries.len()];
    for &(kind, node) in entries {
        let slot = &mut next[kind as usize];
        flat[*slot as usize] = node;
        *slot += 1;
    }
    (offsets, flat)
}

#[inline]
pub(crate) fn resolve_node_ref<'a>(root: Node<'a>, reference: NodeRef) -> Option<Node<'a>> {
    let mut current = root.named_descendant_for_byte_range(reference.start as usize, reference.end as usize)?;
    loop {
        if current.id() == reference.id {
            return Some(current);
        }
        current = current.parent()?;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionSpan {
    pub name: String,
    pub start_line: usize,
    pub end_line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentText {
    pub line: usize,
    pub text: String,
    pub is_documentation: bool,
}

pub struct ParsedFile {
    pub path: String,
    pub language: Language,
    pub text: String,
    pub is_test: bool,
    pub tree: Tree,
    pub line_starts: Vec<usize>,
    pub total_named: usize,
    pub(crate) kind_offsets: Vec<u32>,
    pub(crate) flat_refs: Vec<NodeRef>,
}

impl ParsedFile {
    #[inline]
    fn refs_for_id(&self, id: u16) -> &[NodeRef] {
        let index = id as usize;
        if index + 1 >= self.kind_offsets.len() {
            return &[];
        }
        let start = self.kind_offsets[index] as usize;
        let end = self.kind_offsets[index + 1] as usize;
        &self.flat_refs[start..end]
    }

    #[inline]
    pub fn line_str(&self, one_based_line: usize) -> Option<&str> {
        if one_based_line == 0 || one_based_line > self.line_starts.len() {
            return None;
        }
        let index = one_based_line - 1;
        let start = self.line_starts[index];
        let end = self.line_starts.get(index + 1).copied().unwrap_or(self.text.len());
        let line = self.text.get(start..end)?;
        Some(line.trim_end_matches(&['\r', '\n'][..]))
    }

    #[inline]
    pub fn has_kind(&self, kind: &str) -> bool {
        let id = kind_id_for(self.language, kind);
        id > 0 && !self.refs_for_id(id).is_empty()
    }

    pub fn nodes_of<'a>(&'a self, kinds: &[&str]) -> Vec<Node<'a>> {
        let ids = self.kind_ids(kinds);
        if ids.is_empty() {
            return Vec::new();
        }
        self.indexed_nodes(&ids).unwrap_or_else(|| self.walked_nodes(&ids))
    }

    fn kind_ids(&self, kinds: &[&str]) -> Vec<u16> {
        let mut ids: Vec<u16> = kinds
            .iter()
            .map(|&kind| kind_id_for(self.language, kind))
            .filter(|&id| !self.refs_for_id(id).is_empty())
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    fn indexed_nodes<'a>(&'a self, ids: &[u16]) -> Option<Vec<Node<'a>>> {
        let capacity: usize = ids.iter().map(|&id| self.refs_for_id(id).len()).sum();
        if capacity * 12 > self.total_named {
            return None;
        }
        let root = self.tree.root_node();
        let mut indexed: Vec<(u32, Node<'a>)> = Vec::with_capacity(capacity);
        for &id in ids {
            for &reference in self.refs_for_id(id) {
                indexed.push((reference.preorder, resolve_node_ref(root, reference)?));
            }
        }
        indexed.sort_unstable_by_key(|(preorder, _)| *preorder);
        Some(indexed.into_iter().map(|(_, node)| node).collect())
    }

    fn walked_nodes<'a>(&'a self, ids: &[u16]) -> Vec<Node<'a>> {
        let mut out = Vec::new();
        let mut cursor = self.tree.walk();
        collect_matching_ids(&mut cursor, ids, &mut out);
        out
    }

    pub fn all_named_nodes(&self) -> Vec<Node<'_>> {
        named_subtree(self.tree.root_node())
    }

    #[inline]
    pub fn nodes(&self) -> Vec<Node<'_>> {
        self.all_named_nodes()
    }

    pub fn nodes_by_type(&self) -> HashMap<String, Vec<Node<'_>>> {
        let mut grouped: HashMap<String, Vec<Node<'_>>> = HashMap::new();
        for node in self.all_named_nodes() {
            grouped.entry(node.kind().to_string()).or_default().push(node);
        }
        grouped
    }
}
