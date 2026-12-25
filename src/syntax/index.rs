use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use tree_sitter::{Node, Tree};

use super::constants::Language;
pub use super::csr::NodeRef;
pub(crate) use super::csr::{build_csr_index, walk_named_nodes, with_csr_builder};
use super::csr::{resolve_merged_refs, resolve_preorder_refs};
use super::kinds::kind_id_for;
use super::rust_semantics::RustFileSemantics;
use super::script_semantics::ScriptTestSemantics;
use super::splat::{collect_matching_ids, named_subtree};

const INDEX_WALK_RATIO: usize = 6;
const STACK_KIND_LIMIT: usize = 32;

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

pub(crate) struct CsrIndex {
    pub(crate) kind_offsets: Vec<u32>,
    pub(crate) flat_refs: Vec<NodeRef>,
}

pub struct ParsedFile {
    pub path: String,
    pub language: Language,
    pub text: String,
    pub is_test: bool,
    pub tree: Tree,
    pub line_starts: Vec<usize>,
    pub(crate) csr: OnceLock<CsrIndex>,
    pub(crate) rust_test_scopes: OnceLock<Vec<(usize, usize, usize)>>,
    pub(crate) import_bindings: OnceLock<HashMap<String, String>>,
    pub(crate) imported_names: OnceLock<HashSet<String>>,
    pub(crate) python_parameter_names: OnceLock<Vec<String>>,
    pub(crate) rust_semantics: OnceLock<RustFileSemantics>,
    pub(crate) script_test_semantics: OnceLock<ScriptTestSemantics>,
}

impl ParsedFile {
    #[inline]
    pub(crate) fn has_csr(&self) -> bool {
        self.csr.get().is_some()
    }

    #[inline]
    pub(crate) fn install_csr(&self, csr: CsrIndex) {
        let _ = self.csr.set(csr);
    }

    fn csr(&self) -> &CsrIndex {
        self.csr.get_or_init(|| {
            let kind_count = self.tree.language().node_kind_count();
            if self.tree.root_node().has_error() {
                let kind_offsets = vec![0u32; kind_count + 1];
                return CsrIndex {
                    kind_offsets,
                    flat_refs: Vec::new(),
                };
            }
            let (kind_offsets, flat_refs) = build_csr_index(&mut self.tree.walk(), kind_count);
            CsrIndex {
                kind_offsets,
                flat_refs,
            }
        })
    }

    #[inline]
    pub fn total_named(&self) -> usize {
        self.csr().flat_refs.len()
    }

    #[inline]
    fn refs_for_id(&self, id: u16) -> &[NodeRef] {
        let csr = self.csr();
        let (Some(&start), Some(&end)) = (csr.kind_offsets.get(id as usize), csr.kind_offsets.get(id as usize + 1))
        else {
            return &[];
        };
        &csr.flat_refs[start as usize..end as usize]
    }

    #[inline]
    pub fn line_str(&self, one_based_line: usize) -> Option<&str> {
        let index = one_based_line.checked_sub(1)?;
        let &start = self.line_starts.get(index)?;
        let end = self.line_starts.get(index + 1).copied().unwrap_or(self.text.len());
        Some(self.text.get(start..end)?.trim_end_matches(&['\r', '\n'][..]))
    }

    #[inline]
    pub fn has_kind(&self, kind: &str) -> bool {
        let id = kind_id_for(self.language, kind);
        id > 0 && !self.refs_for_id(id).is_empty()
    }

    pub fn nodes_of<'a>(&'a self, kinds: &[&str]) -> Vec<Node<'a>> {
        if let &[kind] = kinds {
            return self.nodes_of_single(kind);
        }
        if kinds.len() <= STACK_KIND_LIMIT {
            let (buf, len) = self.stack_kind_ids(kinds);
            return self.nodes_for_ids(&buf[..len]);
        }
        let ids = self.kind_ids(kinds);
        self.nodes_for_ids(&ids)
    }

    fn nodes_of_single<'a>(&'a self, kind: &str) -> Vec<Node<'a>> {
        let id = kind_id_for(self.language, kind);
        if id == 0 {
            return Vec::new();
        }
        self.nodes_for_ids(&[id])
    }

    fn stack_kind_ids(&self, kinds: &[&str]) -> ([u16; STACK_KIND_LIMIT], usize) {
        let mut buf = [0u16; STACK_KIND_LIMIT];
        let mut len = 0usize;
        for &kind in kinds {
            let id = kind_id_for(self.language, kind);
            if id > 0 && !self.refs_for_id(id).is_empty() && !buf[..len].contains(&id) {
                buf[len] = id;
                len += 1;
            }
        }
        (buf, len)
    }

    pub(crate) fn nodes_for_ids<'a>(&'a self, ids: &[u16]) -> Vec<Node<'a>> {
        let capacity: usize = ids.iter().map(|&id| self.refs_for_id(id).len()).sum();
        if capacity == 0 {
            return Vec::new();
        }
        self.indexed_nodes(ids, capacity)
            .unwrap_or_else(|| self.walked_nodes(ids, capacity))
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

    fn indexed_nodes<'a>(&'a self, ids: &[u16], capacity: usize) -> Option<Vec<Node<'a>>> {
        if capacity > 2 && capacity * INDEX_WALK_RATIO > self.total_named() {
            return None;
        }
        if let &[id] = ids {
            return resolve_preorder_refs(&self.tree, self.refs_for_id(id));
        }
        resolve_merged_refs(&self.tree, ids.iter().map(|&id| self.refs_for_id(id)), capacity)
    }

    fn walked_nodes<'a>(&'a self, ids: &[u16], capacity: usize) -> Vec<Node<'a>> {
        let mut out = Vec::with_capacity(capacity);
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
            grouped.entry(self.kind_of(node).to_string()).or_default().push(node);
        }
        grouped
    }
}
