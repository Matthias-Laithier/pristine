use super::PAIR_SIZE;
use crate::checks::testing::suite_a::script_scopes::{nodes_in_spans, script_tests};
use crate::syntax::ParsedFile;
use crate::syntax::parsing::subtree_nodes;
use rustc_hash::FxHashSet;
use tree_sitter::Node;
const EXPECT: &[&str] = &["expect", "vitest.expect", "@jest/globals.expect"];
const MATCHERS: &[&str] = &["toBe", "toEqual"];
const COMPARISONS: &[&str] = &["equal", "strictEqual"];
const COMPOUND_LITERALS: &[&str] = &["array", "object"];
const ASSERT_MODULES: &[&str] = &["assert", "assert/strict", "node:assert", "node:assert/strict"];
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
type Candidate<'a> = (Node<'a>, Node<'a>, Node<'a>, bool);
fn unwrap_parens(mut node: Node<'_>) -> Node<'_> {
    while node.kind() == "parenthesized_expression" && node.named_child_count() == 1 {
        let Some(inner) = node.named_child(0) else {
            return node;
        };
        node = inner;
    }
    node
}
fn token_value<'a>(parsed: &'a ParsedFile, node: Node<'_>) -> Option<&'a str> {
    let operator = parsed
        .text_of(node.child_by_field_name("operator"))
        .filter(|operator| !operator.is_empty());
    operator.or_else(|| (node.named_child_count() == 0).then(|| parsed.node_text(node)))
}
fn literal_tokens<'a>(parsed: &'a ParsedFile, side: Node<'a>) -> impl Iterator<Item = (&'a str, Option<&'a str>)> {
    subtree_nodes(side)
        .into_iter()
        .map(|node| (node.kind(), token_value(parsed, node)))
}
fn is_pure_literal(node: Node<'_>) -> bool {
    subtree_nodes(node)
        .into_iter()
        .all(|node| LITERALS.contains(&node.kind()))
}
fn same_value(parsed: &ParsedFile, left: Node<'_>, right: Node<'_>) -> bool {
    if left.kind() != right.kind() {
        return false;
    }
    if left.kind() == "identifier" {
        return parsed.node_text(left) == parsed.node_text(right);
    }
    if !is_pure_literal(left) || !is_pure_literal(right) {
        return false;
    }
    literal_tokens(parsed, left).eq(literal_tokens(parsed, right))
}
fn unwrap_not<'a>(parsed: &ParsedFile, receiver: Node<'a>) -> (Node<'a>, bool) {
    let negated = receiver.kind() == "member_expression"
        && receiver
            .child_by_field_name("property")
            .is_some_and(|property| parsed.node_text(property) == "not");
    match negated {
        true => (receiver.named_child(0).unwrap_or(receiver), true),
        false => (receiver, false),
    }
}
fn expect_candidate<'a>(
    parsed: &ParsedFile,
    call: Node<'a>,
    function: Node<'a>,
    property: &str,
) -> Option<(Node<'a>, Node<'a>)> {
    let (receiver, negated) = unwrap_not(parsed, function.named_child(0)?);
    let arguments = call.child_by_field_name("arguments")?;
    let expected = receiver.child_by_field_name("arguments")?;
    if receiver.kind() != "call_expression" || arguments.named_child_count() != 1 || expected.named_child_count() != 1 {
        return None;
    }
    let left = unwrap_parens(expected.named_child(0)?);
    let right = unwrap_parens(arguments.named_child(0)?);
    let tautological = if negated {
        is_pure_literal(left) && is_pure_literal(right) && !same_value(parsed, left, right)
    } else {
        left.kind() == right.kind()
            && (property == "toEqual" || !COMPOUND_LITERALS.contains(&left.kind()))
            && same_value(parsed, left, right)
    };
    tautological.then_some((receiver, left))
}
fn matcher_candidates<'a>(parsed: &'a ParsedFile) -> Vec<Candidate<'a>> {
    parsed
        .nodes_of(&["property_identifier"])
        .into_iter()
        .filter_map(|property_node| {
            let property = parsed.node_text(property_node);
            MATCHERS.contains(&property).then_some(property)?;
            let function = property_node
                .parent()
                .filter(|parent| parent.kind() == "member_expression")?;
            if function.named_child(0)?.id() == property_node.id() {
                return None;
            }
            let call = function.parent().filter(|call| call.kind() == "call_expression")?;
            call.named_child(0).filter(|callee| callee.id() == function.id())?;
            let (receiver, left) = expect_candidate(parsed, call, function, property)?;
            Some((call, receiver, left, true))
        })
        .collect()
}
fn candidate_for_call<'a>(parsed: &ParsedFile, call: Node<'a>) -> Option<Candidate<'a>> {
    let function = call.named_child(0)?;
    if function.kind() == "member_expression" {
        let property = parsed.text_of(function.child_by_field_name("property")).unwrap_or("");
        if MATCHERS.contains(&property) {
            let (receiver, left) = expect_candidate(parsed, call, function, property)?;
            return Some((call, receiver, left, true));
        }
        if !COMPARISONS.contains(&property) {
            return None;
        }
    } else if function.child_by_field_name("property").is_some() {
        return None;
    }
    let arguments = call
        .child_by_field_name("arguments")
        .filter(|arguments| arguments.named_child_count() >= PAIR_SIZE)?;
    let left = unwrap_parens(arguments.named_child(0)?);
    let right = unwrap_parens(arguments.named_child(1)?);
    (!COMPOUND_LITERALS.contains(&left.kind()) && same_value(parsed, left, right)).then_some((call, call, left, false))
}
fn is_allowed_target(qualified: &str, is_expect: bool) -> bool {
    if is_expect {
        return EXPECT.contains(&qualified);
    }
    let (module, method) = qualified.rsplit_once('.').unwrap_or(("", qualified));
    ASSERT_MODULES.contains(&module) && COMPARISONS.contains(&method)
}
fn assertion_candidates<'a>(parsed: &'a ParsedFile, calls: &[Node<'a>]) -> Vec<Candidate<'a>> {
    if parsed.text.contains("assert") && ASSERT_SOURCE_MARKERS.iter().any(|marker| parsed.text.contains(marker)) {
        calls
            .iter()
            .filter_map(|call| candidate_for_call(parsed, *call))
            .collect()
    } else {
        matcher_candidates(parsed)
    }
}
pub fn typescript_dependent_assertions<'a>(parsed: &'a ParsedFile) -> Vec<(Node<'a>, String)> {
    let calls = parsed.nodes_of(&["call_expression"]);
    if calls.is_empty() {
        return Vec::new();
    }
    let candidates = assertion_candidates(parsed, &calls);
    if candidates.is_empty() {
        return Vec::new();
    }
    let tests = script_tests(parsed);
    let in_tests = test_call_ids(&candidates, &tests.callbacks);
    let mut resolution = tests.resolution;
    let mut found = Vec::new();
    for (call, target, left, is_expect) in candidates {
        if !in_tests.contains(&call.id()) {
            continue;
        }
        let qualified = resolution.qualified(parsed, target);
        if is_allowed_target(qualified.as_str(), is_expect) {
            let message = format!(
                "both sides of the assertion are the same expression '{}'",
                parsed.node_text(left)
            );
            found.push((call, message));
        }
    }
    found
}
fn test_call_ids(candidates: &[Candidate<'_>], callbacks: &[Node<'_>]) -> FxHashSet<usize> {
    let calls: Vec<Node<'_>> = candidates.iter().map(|candidate| candidate.0).collect();
    nodes_in_spans(&calls, callbacks)
        .into_iter()
        .map(|node| node.id())
        .collect()
}
