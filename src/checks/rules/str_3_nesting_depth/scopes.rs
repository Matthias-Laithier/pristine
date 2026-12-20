use tree_sitter::Node;

use crate::checks::definitions::FileVisitor;
use crate::reports::findings::Finding;
use crate::syntax::{IF_KINDS, Language, ParsedFile, line_of};

use super::{CHECK_ID, NESTING_LIMIT, RUST_SCOPE_KINDS, is_else_if, starts_scope};

struct Scope<'a> {
    node: Node<'a>,
    depth: usize,
    deepest: Node<'a>,
    recorded: bool,
}

pub(super) struct NestingVisitor<'a> {
    is_rust: bool,
    scopes: Vec<Scope<'a>>,
    order: Vec<usize>,
    stack: Vec<(usize, usize, usize)>,
}

impl<'a> NestingVisitor<'a> {
    pub(super) fn new(parsed: &'a ParsedFile) -> Self {
        let root = parsed.root();
        Self {
            is_rust: parsed.language == Language::Rust,
            scopes: vec![Scope {
                node: root,
                depth: 0,
                deepest: root,
                recorded: false,
            }],
            order: Vec::new(),
            stack: vec![(root.end_byte(), 0usize, 0usize)],
        }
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

fn pop_finished(stack: &mut Vec<(usize, usize, usize)>, start: usize) {
    while stack.last().is_some_and(|(end, _, _)| start >= *end) {
        stack.pop();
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
    let severity = NESTING_LIMIT.severity_for(scope.depth)?;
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
        severity,
        message,
    ))
}

impl<'a> FileVisitor<'a> for NestingVisitor<'a> {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        pop_finished(&mut self.stack, node.start_byte());
        let Some(&(_, index, depth)) = self.stack.last() else {
            return;
        };
        if starts_scope(node, parsed, self.is_rust) {
            push_scope(&mut self.scopes, &mut self.stack, node);
        } else if !(IF_KINDS.contains(&node.kind()) && is_else_if(node, node.parent())) {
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
            if self.is_rust && RUST_SCOPE_KINDS.contains(&scope.node.kind()) {
                continue;
            }
            if let Some(hit) = nesting_finding(parsed, &scope, &limit) {
                out.push(hit);
            }
        }
    }
}
