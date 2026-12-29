use tree_sitter::Node;

use crate::checks::definitions::FileVisitor;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::{ELSE_CONTAINERS, Language, ParsedFile, kind_name, line_of};

use super::kinds::KindIds;
use super::{CHECK_ID, NESTING_LIMIT, TEST_ROOTS, is_bound_function, may_be_bound_function, may_be_else_if};

fn is_else_if_from_parent(node: Node<'_>, parent_if: Option<Node<'_>>, language: Language) -> bool {
    let Some(parent_if) = parent_if else {
        return false;
    };
    let Some(alt) = child_by_field_id(parent_if, field_ids(language).alternative) else {
        return false;
    };
    if alt.id() == node.id() {
        return true;
    }
    if ELSE_CONTAINERS.contains(&kind_name(language, alt.kind_id())) {
        let mut cursor = alt.walk();
        return alt.named_children(&mut cursor).any(|child| child.id() == node.id());
    }
    false
}

struct Scope<'a> {
    node: Node<'a>,
    depth: usize,
    deepest: Node<'a>,
    recorded: bool,
}

pub(super) struct NestingVisitor<'a> {
    is_rust: bool,
    has_test_call: bool,
    kinds: &'static KindIds,
    scopes: Vec<Scope<'a>>,
    order: Vec<usize>,
    stack: Vec<(usize, usize, usize)>,
    parent_ifs: Vec<Node<'a>>,
}

impl<'a> NestingVisitor<'a> {
    pub(super) fn new(parsed: &'a ParsedFile) -> Self {
        let root = parsed.root();
        let bytes = parsed.bytes();
        let has_test_call = TEST_ROOTS
            .iter()
            .any(|name| memchr::memmem::find(bytes, name).is_some());
        Self {
            is_rust: parsed.language == Language::Rust,
            has_test_call,
            kinds: KindIds::for_language(parsed.language),
            scopes: vec![Scope {
                node: root,
                depth: 0,
                deepest: root,
                recorded: false,
            }],
            order: Vec::new(),
            stack: vec![(root.end_byte(), 0usize, 0usize)],
            parent_ifs: Vec::new(),
        }
    }

    fn starts_scope(&self, node: Node<'_>, parsed: &ParsedFile) -> bool {
        let id = node.kind_id();
        self.kinds.named_fn.contains(&id)
            || (self.is_rust && self.kinds.rust_scope.contains(&id))
            || (!self.is_rust
                && self.kinds.anon_fn.contains(&id)
                && may_be_bound_function(&parsed.text, node.start_byte(), self.has_test_call)
                && is_bound_function(node.parent(), parsed))
    }

    fn check_else_if(&mut self, node: Node<'a>, parsed: &ParsedFile) -> bool {
        if !self.kinds.if_kinds.contains(&node.kind_id()) {
            return false;
        }
        let result = may_be_else_if(&parsed.text, node.start_byte())
            && is_else_if_from_parent(node, self.parent_ifs.last().copied(), parsed.language);
        self.parent_ifs.push(node);
        result
    }
}

fn push_scope<'a>(scopes: &mut Vec<Scope<'a>>, stack: &mut Vec<(usize, usize, usize)>, node: Node<'a>) {
    stack.push((node.end_byte(), scopes.len(), 0));
    scopes.push(Scope {
        node,
        depth: 0,
        deepest: node,
        recorded: false,
    });
}

fn pop_finished<'a>(stack: &mut Vec<(usize, usize, usize)>, parent_ifs: &mut Vec<Node<'a>>, start: usize) {
    while stack.last().is_some_and(|(end, _, _)| start >= *end) {
        stack.pop();
    }
    while parent_ifs.last().is_some_and(|node| start >= node.end_byte()) {
        parent_ifs.pop();
    }
}

fn record<'a>(
    scopes: &mut [Scope<'a>],
    order: &mut Vec<usize>,
    stack: &mut Vec<(usize, usize, usize)>,
    (index, depth): (usize, usize),
    node: Node<'a>,
) {
    let level = depth + 1;
    stack.push((node.end_byte(), index, level));
    let scope = &mut scopes[index];
    if !scope.recorded {
        scope.recorded = true;
        order.push(index);
    }
    if level > scope.depth {
        scope.depth = level;
        scope.deepest = node;
    }
}

fn nesting_finding(parsed: &ParsedFile, scope: &Scope<'_>, limit: &str) -> Option<Finding> {
    if !NESTING_LIMIT.exceeded(scope.depth) {
        return None;
    }
    let name = if scope.node.parent().is_none() {
        "module level code".to_string()
    } else {
        format!("function '{}'", parsed.function_name(scope.node))
    };
    let message = format!(
        "{name} nests {} levels deep ({limit}); invert checks into guard clauses or extract the deepest block into a \
         named helper — do NOT flatten into nested ternaries or inline IIFEs",
        scope.depth
    );
    Some(Finding::code(
        &parsed.path,
        line_of(scope.deepest),
        CHECK_ID,
        Severity::Error,
        message,
    ))
}

impl<'a> FileVisitor<'a> for NestingVisitor<'a> {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        pop_finished(&mut self.stack, &mut self.parent_ifs, node.start_byte());
        let Some(&(_, index, depth)) = self.stack.last() else {
            return;
        };
        if self.starts_scope(node, parsed) {
            push_scope(&mut self.scopes, &mut self.stack, node);
        } else if !self.check_else_if(node, parsed) {
            record(&mut self.scopes, &mut self.order, &mut self.stack, (index, depth), node);
        }
    }

    fn finish(self: Box<Self>, parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        if self.order.is_empty() {
            return;
        }
        let limit = NESTING_LIMIT.describe();
        let mut slots: Vec<Option<Scope<'a>>> = self.scopes.into_iter().map(Some).collect();
        for index in self.order {
            let Some(scope) = slots.get_mut(index).and_then(Option::take) else {
                continue;
            };
            if self.is_rust && self.kinds.rust_scope.contains(&scope.node.kind_id()) {
                continue;
            }
            if let Some(hit) = nesting_finding(parsed, &scope, &limit) {
                out.push(hit);
            }
        }
    }
}
