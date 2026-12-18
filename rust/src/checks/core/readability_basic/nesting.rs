use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Limit};
use crate::syntax::{
    ANONYMOUS_FUNCTION_KINDS, ELSE_CONTAINERS, IF_KINDS, LEVEL_KINDS, Language, NAME_BINDING_KINDS,
    NAMED_FUNCTION_KINDS, ParsedFile, line_of,
};

pub const CHECK_ID: &str = "STR-3";
pub const NESTING_LIMIT: Limit = Limit::new(2, 3);
const RUST_SCOPE_KINDS: &[&str] = &["impl_item", "mod_item"];

static NESTING_KINDS: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
    let mut kinds = LEVEL_KINDS.to_vec();
    kinds.extend_from_slice(NAMED_FUNCTION_KINDS);
    kinds.extend_from_slice(RUST_SCOPE_KINDS);
    kinds
});

static TEST_FRAMEWORK_CALL: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?s)^(describe|context|suite|it|test|bench|beforeEach|afterEach|beforeAll|afterAll)(\.\w+)*(\(.*\))?$")
        .ok()
});

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Nesting Depth",
    summary: concat!(
        "Control-flow nesting depth per function (target 2, hard limit 3); else-if adds no level, a ",
        "comprehension or lambda adds one."
    ),
    languages: CheckLanguages::All,
    run: check_nesting,
};

struct Scope<'a> {
    node: Node<'a>,
    depth: usize,
    deepest: Node<'a>,
    recorded: bool,
}

fn is_bound_function(parent: Option<Node<'_>>, parsed: &ParsedFile) -> bool {
    let Some(parent) = parent else {
        return false;
    };
    if NAME_BINDING_KINDS.contains(&parent.kind()) {
        return true;
    }
    parent.kind() == "arguments"
        && parent
            .parent()
            .filter(|call| call.kind() == "call_expression")
            .and_then(|call| call.child_by_field_name("function"))
            .is_some_and(|function| {
                TEST_FRAMEWORK_CALL
                    .as_ref()
                    .is_some_and(|regex| regex.is_match(parsed.node_text(function)))
            })
}

fn is_else_if(node: Node<'_>, parent: Option<Node<'_>>) -> bool {
    let Some(parent) = parent else {
        return false;
    };
    ELSE_CONTAINERS.contains(&parent.kind())
        || (IF_KINDS.contains(&parent.kind())
            && parent
                .child_by_field_name("alternative")
                .is_some_and(|alternative| alternative.id() == node.id()))
}

fn starts_scope(node: Node<'_>, parsed: &ParsedFile, is_rust: bool) -> bool {
    NAMED_FUNCTION_KINDS.contains(&node.kind())
        || (is_rust && RUST_SCOPE_KINDS.contains(&node.kind()))
        || (!is_rust && ANONYMOUS_FUNCTION_KINDS.contains(&node.kind()) && is_bound_function(node.parent(), parsed))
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

fn scan_depths<'a>(parsed: &'a ParsedFile) -> Vec<Scope<'a>> {
    let is_rust = parsed.language == Language::Rust;
    let root = parsed.root();
    let mut scopes: Vec<Scope<'a>> = vec![Scope {
        node: root,
        depth: 0,
        deepest: root,
        recorded: false,
    }];
    let mut order = Vec::new();
    let mut stack = vec![(root.end_byte(), 0usize, 0usize)];
    for node in parsed.nodes_of(&NESTING_KINDS) {
        pop_finished(&mut stack, node.start_byte());
        let Some(&(_, index, depth)) = stack.last() else {
            break;
        };
        if starts_scope(node, parsed, is_rust) {
            push_scope(&mut scopes, &mut stack, node);
        } else if !(IF_KINDS.contains(&node.kind()) && is_else_if(node, node.parent())) {
            record(&mut scopes, &mut order, &mut stack, (index, depth), node);
        }
    }
    let mut slots: Vec<Option<Scope<'a>>> = scopes.into_iter().map(Some).collect();
    order
        .into_iter()
        .filter_map(|index| slots.get_mut(index).and_then(Option::take))
        .collect()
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

fn check_nesting(parsed: &ParsedFile) -> Vec<Finding> {
    let is_rust = parsed.language == Language::Rust;
    let limit = NESTING_LIMIT.describe();
    scan_depths(parsed)
        .iter()
        .filter(|scope| !is_rust || !RUST_SCOPE_KINDS.contains(&scope.node.kind()))
        .filter_map(|scope| nesting_finding(parsed, scope, &limit))
        .collect()
}
