use memchr::memmem;
use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::reports::findings::Finding;
use crate::syntax::ParsedFile;
use crate::syntax::calls::calls_in;

use super::warning;

const LIMIT: usize = 4;
const MOCK_CHAIN_METHODS: &[&str] = &["returning", "return_const", "times", "with", "withf", "once", "never"];
const OVER_MOCK_FIX: &str = "use a small fake at an external boundary and assert observable behavior";

#[derive(Default)]
struct Setup {
    expectations: usize,
    timed: FxHashSet<usize>,
    constructors: usize,
    chained: FxHashSet<usize>,
}

pub(super) fn may_reach_limit(bytes: &[u8]) -> bool {
    memmem::find_iter(bytes, b"Mock").nth(LIMIT - 1).is_some()
        || memmem::find_iter(bytes, b"expect_").nth(LIMIT - 1).is_some()
}

fn is_expectation(name: &str) -> bool {
    name.starts_with("expect_") && !matches!(name, "expect_err" | "expect_none" | "expect_ok")
}

fn is_mock_identifier(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if !matches!(node.kind(), "identifier" | "type_identifier") {
        return false;
    }
    let name = parsed.node_text(node);
    name == "mockall" || name == "automock" || name.starts_with("Mock")
}

fn advance_preorder(cursor: &mut tree_sitter::TreeCursor<'_>) -> bool {
    if cursor.goto_first_child() || cursor.goto_next_sibling() {
        return true;
    }
    while !cursor.goto_next_sibling() {
        if !cursor.goto_parent() {
            return false;
        }
    }
    true
}

fn has_mock_context(parsed: &ParsedFile) -> bool {
    if !parsed.text.contains("mockall") && !parsed.text.contains("automock") && !parsed.text.contains("Mock") {
        return false;
    }
    let mut cursor = parsed.tree.walk();
    loop {
        if is_mock_identifier(parsed, cursor.node()) {
            return true;
        }
        if !advance_preorder(&mut cursor) {
            return false;
        }
    }
}

fn method<'a, 'tree>(parsed: &'a ParsedFile, call: Node<'tree>) -> Option<(&'a str, Node<'tree>)> {
    let function = call.child_by_field_name("function")?;
    if function.kind() != "field_expression" {
        return None;
    }
    let name = parsed.text_of(function.child_by_field_name("field"))?;
    Some((name, function.child_by_field_name("value")?))
}

fn chain_expectation(parsed: &ParsedFile, node: Node<'_>) -> Option<usize> {
    let (name, receiver) = method(parsed, node)?;
    if is_expectation(name) {
        Some(node.id())
    } else {
        chain_expectation(parsed, receiver)
    }
}

fn is_mock_constructor(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let slice = &parsed.bytes()[call.start_byte()..call.end_byte()];
    if memmem::find(slice, b"Mock").is_none() {
        return false;
    }
    let callee = parsed.callee_of(call);
    let Some((owner, method)) = callee.rsplit_once("::") else {
        return false;
    };
    matches!(method, "new" | "default") && owner.rsplit("::").next().is_some_and(|name| name.starts_with("Mock"))
}

fn record_call(parsed: &ParsedFile, call: Node<'_>, setup: &mut Setup, mock_context: bool) {
    if is_mock_constructor(parsed, call) {
        setup.constructors += 1;
    }
    if let Some((name, receiver)) = method(parsed, call) {
        if MOCK_CHAIN_METHODS.contains(&name)
            && let Some(expectation) = chain_expectation(parsed, receiver)
        {
            setup.chained.insert(expectation);
        }
        if name == "times"
            && let Some(expectation) = chain_expectation(parsed, receiver)
        {
            setup.timed.insert(expectation);
        }
        if is_expectation(name) && (mock_context || setup.chained.contains(&call.id())) {
            setup.expectations += 1;
        }
    }
}

fn mock_setup(parsed: &ParsedFile, function: Node<'_>, mock_context: bool) -> Setup {
    let mut setup = Setup::default();
    let Some(body) = function.child_by_field_name("body") else {
        return setup;
    };
    for (call, _, _) in calls_in(&parsed.text, body, "call_expression") {
        record_call(parsed, call, &mut setup, mock_context);
    }
    setup
}

fn test_finding(parsed: &ParsedFile, function: Node<'_>, mock_context: bool) -> Option<Finding> {
    let setup = mock_setup(parsed, function, mock_context);
    let (reason, count) = if setup.timed.len() >= LIMIT {
        ("over-specified .times(...) call counts", setup.timed.len())
    } else if setup.expectations >= LIMIT || setup.constructors >= LIMIT {
        ("heavy mock setup", setup.expectations + setup.constructors)
    } else {
        return None;
    };
    let name = parsed.function_name(function);
    let message = format!("test '{name}': {reason} across {count} mock setups; {OVER_MOCK_FIX}");
    Some(warning(parsed, function, message))
}

pub(super) fn findings_for_candidates(parsed: &ParsedFile, candidates: Vec<Node<'_>>) -> Vec<Finding> {
    if candidates.is_empty() {
        return Vec::new();
    }
    let mock_context = has_mock_context(parsed);
    candidates
        .into_iter()
        .filter_map(|function| test_finding(parsed, function, mock_context))
        .collect()
}
