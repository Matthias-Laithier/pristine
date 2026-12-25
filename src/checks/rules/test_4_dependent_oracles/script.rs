use std::num::NonZeroU16;

use super::PAIR_SIZE;
use crate::syntax::ParsedFile;
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::parsing::subtree_nodes;
use tree_sitter::Node;
const MATCHERS: &[&str] = &["toBe", "toEqual"];
const COMPARISONS: &[&str] = &["equal", "strictEqual"];
const COMPOUND_LITERALS: &[&str] = &["array", "object"];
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
pub(super) fn is_matcher_name(name: &str) -> bool {
    MATCHERS.contains(&name)
}
pub(super) type Candidate<'a> = (Node<'a>, Node<'a>, Node<'a>, bool);
fn unwrap_parens<'a>(parsed: &ParsedFile, mut node: Node<'a>) -> Node<'a> {
    while parsed.kind_of(node) == "parenthesized_expression" && node.named_child_count() == 1 {
        let Some(inner) = node.named_child(0) else {
            return node;
        };
        node = inner;
    }
    node
}
fn token_value<'a>(parsed: &'a ParsedFile, node: Node<'_>) -> Option<&'a str> {
    let operator = parsed
        .text_of(child_by_field_id(node, field_ids(parsed.language).operator))
        .filter(|operator| !operator.is_empty());
    operator.or_else(|| (node.named_child_count() == 0).then(|| parsed.node_text(node)))
}
fn literal_tokens<'a>(parsed: &'a ParsedFile, side: Node<'a>) -> impl Iterator<Item = (&'a str, Option<&'a str>)> {
    subtree_nodes(side)
        .into_iter()
        .map(|node| (parsed.kind_of(node), token_value(parsed, node)))
}
fn is_pure_literal(parsed: &ParsedFile, node: Node<'_>) -> bool {
    subtree_nodes(node)
        .into_iter()
        .all(|node| LITERALS.contains(&parsed.kind_of(node)))
}
fn same_value(parsed: &ParsedFile, left: Node<'_>, right: Node<'_>) -> bool {
    if parsed.kind_of(left) != parsed.kind_of(right) {
        return false;
    }
    if parsed.kind_of(left) == "identifier" {
        return parsed.node_text(left) == parsed.node_text(right);
    }
    if !is_pure_literal(parsed, left) || !is_pure_literal(parsed, right) {
        return false;
    }
    literal_tokens(parsed, left).eq(literal_tokens(parsed, right))
}
fn unwrap_not<'a>(parsed: &ParsedFile, receiver: Node<'a>, prop_field: Option<NonZeroU16>) -> (Node<'a>, bool) {
    let negated = parsed.kind_of(receiver) == "member_expression"
        && child_by_field_id(receiver, prop_field).is_some_and(|property| parsed.node_text(property) == "not");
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
    prop_field: Option<NonZeroU16>,
) -> Option<(Node<'a>, Node<'a>)> {
    let args_field = field_ids(parsed.language).arguments;
    let (receiver, negated) = unwrap_not(parsed, function.named_child(0)?, prop_field);
    let arguments = child_by_field_id(call, args_field)?;
    let expected = child_by_field_id(receiver, args_field)?;
    if parsed.kind_of(receiver) != "call_expression"
        || arguments.named_child_count() != 1
        || expected.named_child_count() != 1
    {
        return None;
    }
    let left = unwrap_parens(parsed, expected.named_child(0)?);
    let right = unwrap_parens(parsed, arguments.named_child(0)?);
    let tautological = if negated {
        is_pure_literal(parsed, left) && is_pure_literal(parsed, right) && !same_value(parsed, left, right)
    } else {
        parsed.kind_of(left) == parsed.kind_of(right)
            && (property == "toEqual" || !COMPOUND_LITERALS.contains(&parsed.kind_of(left)))
            && same_value(parsed, left, right)
    };
    tautological.then_some((receiver, left))
}
fn matcher_candidates<'a>(
    parsed: &'a ParsedFile,
    properties: &[Node<'a>],
    prop_field: Option<NonZeroU16>,
) -> Vec<Candidate<'a>> {
    properties
        .iter()
        .copied()
        .filter_map(|property_node| {
            let property = parsed.node_text(property_node);
            let function = property_node
                .parent()
                .filter(|parent| parsed.kind_of(*parent) == "member_expression")?;
            if function.named_child(0)?.id() == property_node.id() {
                return None;
            }
            let call = function
                .parent()
                .filter(|call| parsed.kind_of(*call) == "call_expression")?;
            call.named_child(0).filter(|callee| callee.id() == function.id())?;
            let (receiver, left) = expect_candidate(parsed, call, function, property, prop_field)?;
            Some((call, receiver, left, true))
        })
        .collect()
}
fn candidate_for_call<'a>(
    parsed: &ParsedFile,
    call: Node<'a>,
    prop_field: Option<NonZeroU16>,
) -> Option<Candidate<'a>> {
    let function = call.named_child(0)?;
    if parsed.kind_of(function) == "member_expression" {
        let property = parsed.text_of(child_by_field_id(function, prop_field)).unwrap_or("");
        if MATCHERS.contains(&property) {
            let (receiver, left) = expect_candidate(parsed, call, function, property, prop_field)?;
            return Some((call, receiver, left, true));
        }
        if !COMPARISONS.contains(&property) {
            return None;
        }
    } else if child_by_field_id(function, prop_field).is_some() {
        return None;
    }
    let arguments = child_by_field_id(call, field_ids(parsed.language).arguments)
        .filter(|arguments| arguments.named_child_count() >= PAIR_SIZE)?;
    let left = unwrap_parens(parsed, arguments.named_child(0)?);
    let right = unwrap_parens(parsed, arguments.named_child(1)?);
    (!COMPOUND_LITERALS.contains(&parsed.kind_of(left)) && same_value(parsed, left, right))
        .then_some((call, call, left, false))
}
pub(super) fn collect_candidates<'a>(
    parsed: &'a ParsedFile,
    calls: &[Node<'a>],
    properties: &[Node<'a>],
    has_assert: bool,
    prop_field: Option<NonZeroU16>,
) -> Vec<Candidate<'a>> {
    if has_assert {
        calls
            .iter()
            .filter_map(|call| candidate_for_call(parsed, *call, prop_field))
            .collect()
    } else {
        matcher_candidates(parsed, properties, prop_field)
    }
}
