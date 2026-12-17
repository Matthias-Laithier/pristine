//! Script matcher analysis for TEST-4.
//!
//! Port of `pristine/checks/testing/dependent_oracles/typescript.py`.

use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::script_scopes::{nodes_in_spans, script_tests};
use crate::syntax::ParsedFile;
use crate::syntax::parsing::subtree_nodes;

const PAIR_SIZE: usize = 2;
const EXPECT: &[&str] = &["expect", "vitest.expect", "@jest/globals.expect"];
const MATCHERS: &[&str] = &["toBe", "toEqual"];
const COMPARISONS: &[&str] = &["equal", "strictEqual"];
const COMPOUND_LITERALS: &[&str] = &["array", "object"];
const ASSERT_MODULES: &[&str] = &["assert", "assert/strict", "node:assert", "node:assert/strict"];
const ASSERT_COMPARISONS: &[&str] = &["equal", "strictEqual"];
const ASSERT_SOURCE_MARKERS: &[&str] = &["'assert", "\"assert", "`assert", ":assert"];
const LITERALS: &[&str] = &[
    "number",
    "string",
    "string_fragment",
    "escape_sequence",
    "true",
    "false",
    "null",
    "undefined",
    "unary_expression",
    "parenthesized_expression",
    "array",
    "object",
    "pair",
    "property_identifier",
];

fn unwrap(node: Node<'_>) -> Node<'_> {
    let mut current = node;
    while current.kind() == "parenthesized_expression" && current.named_child_count() == 1 {
        current = current.named_child(0).expect("single named child");
    }
    current
}

fn literal_tokens<'a>(parsed: &'a ParsedFile, side: Node<'a>) -> Vec<(&'a str, Option<&'a str>)> {
    subtree_nodes(side)
        .into_iter()
        .map(|node| {
            let operator = node
                .child_by_field_name("operator")
                .map(|operator| parsed.node_text(operator))
                .filter(|operator| !operator.is_empty());
            let value = operator.or_else(|| (node.named_child_count() == 0).then(|| parsed.node_text(node)));
            (node.kind(), value)
        })
        .collect()
}

fn same_value(parsed: &ParsedFile, left: Node<'_>, right: Node<'_>) -> bool {
    if left.kind() != right.kind() {
        return false;
    }
    if left.kind() == "identifier" {
        return parsed.node_text(left) == parsed.node_text(right);
    }
    if !LITERALS.contains(&left.kind()) {
        return false;
    }
    if [left, right]
        .into_iter()
        .flat_map(subtree_nodes)
        .any(|node| !LITERALS.contains(&node.kind()))
    {
        return false;
    }
    literal_tokens(parsed, left) == literal_tokens(parsed, right)
}

fn is_pure_literal(node: Node<'_>) -> bool {
    LITERALS.contains(&node.kind())
        && subtree_nodes(node)
            .into_iter()
            .all(|node| LITERALS.contains(&node.kind()))
}

fn pair_from(arguments: Option<Node<'_>>) -> Option<(Node<'_>, Node<'_>)> {
    let arguments = arguments?;
    if arguments.named_child_count() < PAIR_SIZE {
        return None;
    }
    Some((unwrap(arguments.named_child(0)?), unwrap(arguments.named_child(1)?)))
}

fn is_tautological_expect(parsed: &ParsedFile, left: Node<'_>, right: Node<'_>, property: &str, negated: bool) -> bool {
    if negated {
        return is_pure_literal(left) && is_pure_literal(right) && !same_value(parsed, left, right);
    }
    left.kind() == right.kind()
        && (property == "toEqual" || !COMPOUND_LITERALS.contains(&left.kind()))
        && same_value(parsed, left, right)
}

fn unwrap_not<'a>(parsed: &ParsedFile, receiver: Node<'a>) -> (Node<'a>, bool) {
    if receiver.kind() == "member_expression"
        && receiver.named_child_count() > 0
        && receiver
            .child_by_field_name("property")
            .is_some_and(|property| parsed.node_text(property) == "not")
    {
        return (receiver.named_child(0).expect("receiver child"), true);
    }
    (receiver, false)
}

fn expect_candidate<'a>(
    parsed: &ParsedFile,
    call: Node<'a>,
    function: Node<'a>,
    property: &str,
) -> Option<(Node<'a>, Node<'a>)> {
    if function.named_child_count() == 0 {
        return None;
    }
    let (receiver, negated) = unwrap_not(parsed, function.named_child(0)?);
    let arguments = call.child_by_field_name("arguments")?;
    if receiver.kind() != "call_expression" || arguments.named_child_count() != 1 {
        return None;
    }
    let expected = receiver.child_by_field_name("arguments")?;
    if expected.named_child_count() != 1 {
        return None;
    }
    let first = expected.named_child(0)?;
    let second = arguments.named_child(0)?;
    let left = if first.kind() == "parenthesized_expression" {
        unwrap(first)
    } else {
        first
    };
    let right = if second.kind() == "parenthesized_expression" {
        unwrap(second)
    } else {
        second
    };
    is_tautological_expect(parsed, left, right, property, negated).then_some((receiver, left))
}

fn matcher_name(property: &str) -> Option<&'static str> {
    if property.len() == 4 && property == "toBe" {
        Some("toBe")
    } else if property.len() == 7 && property == "toEqual" {
        Some("toEqual")
    } else {
        None
    }
}

fn matcher_candidates<'a>(parsed: &'a ParsedFile) -> Vec<(Node<'a>, Node<'a>, Node<'a>, bool)> {
    let mut candidates = Vec::new();
    for property_node in parsed.nodes_of(&["property_identifier"]) {
        let Some(property) = matcher_name(parsed.node_text(property_node)) else {
            continue;
        };
        let Some(function) = property_node.parent() else {
            continue;
        };
        if function.kind() != "member_expression"
            || function.named_child_count() == 0
            || function
                .named_child(0)
                .is_some_and(|object| object.id() == property_node.id())
        {
            continue;
        }
        let Some(call) = function.parent() else {
            continue;
        };
        if call.kind() != "call_expression"
            || call.named_child_count() == 0
            || call.named_child(0).is_none_or(|callee| callee.id() != function.id())
        {
            continue;
        }
        if let Some((receiver, left)) = expect_candidate(parsed, call, function, property) {
            candidates.push((call, receiver, left, true));
        }
    }
    candidates
}

fn candidate_for_call<'a>(parsed: &ParsedFile, call: Node<'a>) -> Option<(Node<'a>, Node<'a>, Node<'a>, bool)> {
    if call.named_child_count() == 0 {
        return None;
    }
    let function = call.named_child(0)?;
    if function.kind() == "member_expression" {
        let property = function
            .child_by_field_name("property")
            .map(|property| parsed.node_text(property))
            .unwrap_or("");
        if MATCHERS.contains(&property) {
            let hit = expect_candidate(parsed, call, function, property)?;
            return Some((call, hit.0, hit.1, true));
        }
        if !COMPARISONS.contains(&property) {
            return None;
        }
    } else if function.child_by_field_name("property").is_some() {
        return None;
    }
    let (left, right) = pair_from(call.child_by_field_name("arguments"))?;
    (!COMPOUND_LITERALS.contains(&left.kind()) && same_value(parsed, left, right)).then_some((call, call, left, false))
}

fn all_candidates<'a>(parsed: &ParsedFile, calls: &[Node<'a>]) -> Vec<(Node<'a>, Node<'a>, Node<'a>, bool)> {
    calls
        .iter()
        .filter_map(|call| candidate_for_call(parsed, *call))
        .collect()
}

fn is_assert_method(qualified: &str) -> bool {
    let (module, method) = qualified.rsplit_once('.').unwrap_or(("", qualified));
    ASSERT_MODULES.contains(&module) && ASSERT_COMPARISONS.contains(&method)
}

pub fn typescript_dependent_assertions<'a>(parsed: &'a ParsedFile) -> Vec<(Node<'a>, String)> {
    let calls = parsed.nodes_of(&["call_expression"]);
    if calls.is_empty() {
        return Vec::new();
    }
    let has_assert =
        parsed.text.contains("assert") && ASSERT_SOURCE_MARKERS.iter().any(|marker| parsed.text.contains(marker));
    let candidates = if has_assert {
        all_candidates(parsed, &calls)
    } else {
        matcher_candidates(parsed)
    };
    if candidates.is_empty() {
        return Vec::new();
    }
    let tests = script_tests(parsed);
    let call_nodes: Vec<Node<'_>> = candidates.iter().map(|candidate| candidate.0).collect();
    let in_tests: FxHashSet<usize> = nodes_in_spans(&call_nodes, &tests.callbacks)
        .into_iter()
        .map(|node| node.id())
        .collect();
    let mut resolution = tests.resolution;
    let mut found = Vec::new();
    for (call, target, left, is_expect) in candidates {
        if !in_tests.contains(&call.id()) {
            continue;
        }
        let qualified = resolution.qualified(parsed, target);
        let allowed = if is_expect {
            EXPECT.contains(&qualified.as_str())
        } else {
            is_assert_method(&qualified)
        };
        if allowed {
            found.push((
                call,
                format!(
                    "both sides of the assertion are the same expression '{}'",
                    parsed.node_text(left)
                ),
            ));
        }
    }
    found
}
