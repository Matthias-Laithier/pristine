use crate::syntax::ParsedFile;
use rustc_hash::FxHashMap;
use std::cell::RefCell;
use std::rc::Rc;
use tree_sitter::Node;

type NodeKinds = Vec<&'static str>;
type CachedNodes<'tree> = Rc<Vec<Node<'tree>>>;

pub struct NodeBatch<'tree> {
    nodes: CachedNodes<'tree>,
    index: usize,
}

impl<'tree> NodeBatch<'tree> {
    fn new(nodes: CachedNodes<'tree>) -> Self {
        Self { nodes, index: 0 }
    }

    fn len(&self) -> usize {
        self.nodes.len().saturating_sub(self.index)
    }
}

impl<'tree> Iterator for NodeBatch<'tree> {
    type Item = Node<'tree>;

    fn next(&mut self) -> Option<Self::Item> {
        let node = self.nodes.get(self.index).copied()?;
        self.index += 1;
        Some(node)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = self.len();
        (len, Some(len))
    }
}

impl ExactSizeIterator for NodeBatch<'_> {}

pub struct NodeCache<'tree> {
    parsed: &'tree ParsedFile,
    cache: RefCell<FxHashMap<NodeKinds, CachedNodes<'tree>>>,
}

impl<'tree> NodeCache<'tree> {
    pub fn new(parsed: &'tree ParsedFile) -> Self {
        Self {
            parsed,
            cache: RefCell::new(FxHashMap::default()),
        }
    }

    pub fn nodes(&self, kinds: &[&'static str]) -> NodeBatch<'tree> {
        let cached = self.cache.borrow().get(kinds).cloned();
        let nodes = cached.unwrap_or_else(|| {
            let nodes = Rc::new(self.parsed.nodes_of(kinds));
            self.cache.borrow_mut().insert(kinds.to_vec(), Rc::clone(&nodes));
            nodes
        });
        NodeBatch::new(nodes)
    }

    pub fn has_kind(&self, kind: &str) -> bool {
        self.parsed.has_kind(kind)
    }
}
