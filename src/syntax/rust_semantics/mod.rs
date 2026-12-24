mod uses;

use std::cmp::Reverse;

use rustc_hash::FxHashMap;
use tree_sitter::Node;

use super::fields::{child_by_field_id, field_ids};
use super::{Language, ParsedFile, is_in_rust_test_scope};
use uses::{ParentFrame, UseScope, advance_sibling_or_pop, may_have_use_or_mod, rust_kinds};

pub use uses::{RustUseBindings, collect_use_declaration, is_module_container};

#[derive(Debug, Default)]
pub struct RustFileSemantics {
    pub root_id: usize,
    pub has_mod_item: bool,
    pub has_use_as_clause: bool,
    pub has_drop: bool,
    pub root_uses: Option<RustUseBindings>,
    pub other_uses: FxHashMap<usize, RustUseBindings>,
    pub tests_mod_ranges: Vec<(usize, usize)>,
    use_scopes: Vec<UseScope>,
}

impl RustFileSemantics {
    pub(crate) fn build(parsed: &ParsedFile) -> Self {
        let root = parsed.root();
        let has_error = root.has_error();
        let mut semantics = Self {
            root_id: root.id(),
            has_mod_item: has_error,
            has_use_as_clause: has_error,
            has_drop: parsed.text.contains("drop"),
            ..Self::default()
        };
        if has_error || !may_have_use_or_mod(&parsed.text) {
            return semantics;
        }
        semantics.walk(parsed);
        if semantics.use_scopes.len() > 1 {
            semantics
                .use_scopes
                .sort_unstable_by_key(|scope| (scope.start, Reverse(scope.end)));
        }
        semantics
    }

    fn walk(&mut self, parsed: &ParsedFile) {
        let mut cursor = parsed.tree.walk();
        if !cursor.goto_first_child() {
            return;
        }
        let kinds = rust_kinds();
        let flags = (parsed.text.contains("tests"), parsed.text.contains("as"));
        let mut stack = Vec::with_capacity(32);
        stack.push(ParentFrame::root(parsed.tree.root_node()));
        loop {
            let (top_level, node) = (stack.len() == 1, cursor.node());
            let Some(parent) = stack.last_mut() else {
                return;
            };
            let parent_kind = parent.kind_id;
            if node.is_named() && self.visit_node(parsed, node, parent, top_level, flags) && cursor.goto_first_child() {
                let is_mod = node.kind_id() == kinds.declaration_list && parent_kind == kinds.mod_item;
                stack.push(ParentFrame::child(node, is_mod));
                continue;
            }
            if !advance_sibling_or_pop(&mut cursor, &mut stack) {
                return;
            }
        }
    }

    fn visit_node(
        &mut self,
        parsed: &ParsedFile,
        node: Node<'_>,
        parent: &mut ParentFrame,
        top_level: bool,
        (check_tests, check_as): (bool, bool),
    ) -> bool {
        let kinds = rust_kinds();
        let kind_id = node.kind_id();
        if kind_id == kinds.use_declaration {
            self.record_use(parsed, node, parent);
            return check_as && !self.has_use_as_clause;
        }
        if kind_id == kinds.use_as_clause {
            self.has_use_as_clause = true;
            return false;
        }
        if kind_id == kinds.mod_item {
            self.record_mod_item(parsed, node, check_tests);
            return node.child_count() > 0;
        }
        if kind_id == kinds.declaration_list && parent.kind_id == kinds.mod_item {
            self.use_scopes.push(UseScope::from_node(node, true));
            return node.child_count() > 0;
        }
        node.child_count() > 0 && (!top_level || may_have_use_or_mod(parsed.node_text(node)))
    }

    fn record_use(&mut self, parsed: &ParsedFile, node: Node<'_>, parent: &mut ParentFrame) {
        if is_in_rust_test_scope(parsed, node) {
            return;
        }
        if parent.id == self.root_id {
            collect_use_declaration(
                parsed,
                node,
                self.root_uses.get_or_insert_with(RustUseBindings::default),
            );
            return;
        }
        if parent.kind_id != rust_kinds().block && !parent.is_module {
            return;
        }
        collect_use_declaration(parsed, node, self.other_uses.entry(parent.id).or_default());
        if !parent.recorded_scope {
            parent.recorded_scope = true;
            self.use_scopes.push(parent.as_scope());
        }
    }

    fn record_mod_item(&mut self, parsed: &ParsedFile, node: Node<'_>, check_tests: bool) {
        self.has_mod_item = true;
        if check_tests
            && child_by_field_id(node, field_ids(Language::Rust).name)
                .is_some_and(|name| parsed.node_text(name) == "tests")
        {
            self.tests_mod_ranges.push((node.start_byte(), node.end_byte()));
        }
    }

    #[inline]
    pub fn in_test_scope(&self, parsed: &ParsedFile, node: Node<'_>) -> bool {
        if is_in_rust_test_scope(parsed, node) {
            return true;
        }
        let (start, end) = (node.start_byte(), node.end_byte());
        self.tests_mod_ranges
            .iter()
            .any(|&(mod_start, mod_end)| mod_start <= start && end <= mod_end)
    }

    #[inline]
    pub fn container_uses(&self, container_id: usize) -> Option<&RustUseBindings> {
        if container_id == self.root_id {
            self.root_uses.as_ref()
        } else {
            self.other_uses.get(&container_id)
        }
    }

    #[inline]
    fn container_use(&self, container_id: usize, head: &str) -> Option<&str> {
        self.container_uses(container_id)
            .and_then(|map| map.get(head))
            .map(String::as_str)
    }

    #[inline]
    pub fn lookup_use(&self, node: Node<'_>, head: &str) -> Option<&str> {
        if (self.root_uses.is_none() && self.other_uses.is_empty()) || node.id() == self.root_id {
            return None;
        }
        if self.use_scopes.is_empty() {
            return self.root_uses.as_ref()?.get(head).map(String::as_str);
        }
        self.lookup_scoped_use(node, head)
    }

    fn lookup_scoped_use(&self, node: Node<'_>, head: &str) -> Option<&str> {
        let (start, end, node_id) = (node.start_byte(), node.end_byte(), node.id());
        let limit = self.use_scopes.partition_point(|scope| scope.start <= start);
        for scope in self.use_scopes[..limit].iter().rev() {
            if end > scope.end || scope.id == node_id {
                continue;
            }
            if scope.is_module {
                return self.container_use(scope.id, head);
            }
            if let Some(found) = self.container_use(scope.id, head) {
                return Some(found);
            }
        }
        self.root_uses.as_ref()?.get(head).map(String::as_str)
    }
}

impl ParsedFile {
    pub fn rust_semantics(&self) -> &RustFileSemantics {
        self.rust_semantics.get_or_init(|| RustFileSemantics::build(self))
    }
}
