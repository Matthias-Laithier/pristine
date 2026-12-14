from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.testing.script_scopes import nodes_in_spans, script_tests
from pristine.syntax.parsing import ParsedFile, all_nodes

PAIR_SIZE = 2
EXPECT = frozenset({"expect", "vitest.expect", "@jest/globals.expect"})
MATCHERS = frozenset({"toBe", "toEqual"})
MATCHER_BYTES = frozenset({b"toBe", b"toEqual"})
TO_BE_LENGTH = 4
TO_EQUAL_LENGTH = 7
COMPARISONS = frozenset({"equal", "strictEqual"})
COMPOUND_LITERALS = frozenset({"array", "object"})
ASSERT_SOURCE_MARKERS = ("'assert", '"assert', "`assert", ":assert")
ASSERT_METHODS = frozenset(
    f"{m}.{c}" for m in ("assert", "assert/strict", "node:assert", "node:assert/strict") for c in COMPARISONS
)
LITERALS = frozenset(
    {"number", "string", "string_fragment", "escape_sequence", "true", "false", "null", "undefined"}
    | {"unary_expression", "parenthesized_expression", "array", "object", "pair", "property_identifier"}
)


def unwrap(node: Node) -> Node:
    while node.type == "parenthesized_expression" and node.named_child_count == 1:
        node = node.named_child(0)
    return node


def _literal_tokens(parsed: ParsedFile, side: Node) -> list[tuple[str, str | None]]:
    text_of = parsed.text_of
    return [
        (n.type, text_of(n.child_by_field_name("operator")) or (text_of(n) if not n.named_child_count else None))
        for n in all_nodes(side)
    ]


def same_value(parsed: ParsedFile, left: Node, right: Node) -> bool:
    if left.type != right.type:
        return False
    if left.type == "identifier":
        return parsed.text_of(left) == parsed.text_of(right)
    if left.type not in LITERALS:
        return False
    if any(node.type not in LITERALS for side in (left, right) for node in all_nodes(side)):
        return False
    return _literal_tokens(parsed, left) == _literal_tokens(parsed, right)


def _pair_from(args: Node | None) -> tuple[Node, Node] | None:
    if args is None or args.named_child_count < PAIR_SIZE:
        return None
    return unwrap(args.named_child(0)), unwrap(args.named_child(1))


def _is_pure_literal(node: Node) -> bool:
    return node.type in LITERALS and all(n.type in LITERALS for n in all_nodes(node))


def _unwrap_not(parsed: ParsedFile, recv: Node) -> tuple[Node, bool]:
    if (
        recv.type == "member_expression"
        and recv.named_child_count
        and parsed.text_of(recv.child_by_field_name("property")) == "not"
    ):
        return recv.named_child(0), True
    return recv, False


def _is_tautological_expect(parsed: ParsedFile, left: Node, right: Node, prop: str, *, negated: bool) -> bool:
    if negated:
        return _is_pure_literal(left) and _is_pure_literal(right) and not same_value(parsed, left, right)
    return (
        left.type == right.type
        and (prop == "toEqual" or left.type not in COMPOUND_LITERALS)
        and same_value(parsed, left, right)
    )


def _expect_candidate(parsed: ParsedFile, call: Node, fn: Node, prop: str) -> tuple[Node, Node, bool] | None:
    if not fn.named_child_count:
        return None
    recv, negated = _unwrap_not(parsed, fn.named_child(0))
    args = call.child_by_field_name("arguments")
    if recv.type != "call_expression" or args is None or args.named_child_count != 1:
        return None
    expected = recv.child_by_field_name("arguments")
    if expected is None or expected.named_child_count != 1:
        return None
    first, second = expected.named_child(0), args.named_child(0)
    left = unwrap(first) if first.type == "parenthesized_expression" else first
    right = unwrap(second) if second.type == "parenthesized_expression" else second
    return (recv, left, True) if _is_tautological_expect(parsed, left, right, prop, negated=negated) else None


def _matcher_name(text: str, *, is_ascii: bool, prop_node: Node) -> str | None:
    start, end = prop_node.start_byte, prop_node.end_byte
    length = end - start
    if length not in (TO_BE_LENGTH, TO_EQUAL_LENGTH):
        return None
    if is_ascii:
        prop = text[start:end]
        return prop if prop in MATCHERS else None
    if prop_node.text not in MATCHER_BYTES:
        return None
    return "toBe" if length == TO_BE_LENGTH else "toEqual"


def _collect_matcher_candidates(parsed: ParsedFile) -> list[tuple[Node, Node, Node, bool]]:
    props = parsed.nodes_by_type.get("property_identifier")
    if props is None:
        return []
    text, is_ascii = parsed.text, parsed.is_ascii
    candidates: list[tuple[Node, Node, Node, bool]] = []
    for prop_node in props:
        if (prop := _matcher_name(text, is_ascii=is_ascii, prop_node=prop_node)) is None:
            continue
        fn = prop_node.parent
        if fn is None or fn.type != "member_expression" or fn.named_child(0) == prop_node:
            continue
        call = fn.parent
        if call is None or call.type != "call_expression" or call.named_child(0) != fn:
            continue
        if (hit := _expect_candidate(parsed, call, fn, prop)) is not None:
            candidates.append((call, hit[0], hit[1], hit[2]))
    return candidates


def _candidate_for_call(parsed: ParsedFile, call: Node) -> tuple[Node, Node, Node, bool] | None:
    if not call.named_child_count:
        return None
    fn = call.named_child(0)
    if fn.type == "member_expression":
        prop = parsed.text_of(fn.child_by_field_name("property"))
        if prop in MATCHERS:
            hit = _expect_candidate(parsed, call, fn, prop)
            return None if hit is None else (call, hit[0], hit[1], hit[2])
        if prop not in COMPARISONS:
            return None
    elif fn.child_by_field_name("property") is not None:
        return None
    pair = _pair_from(call.child_by_field_name("arguments"))
    if pair is not None and pair[0].type not in COMPOUND_LITERALS and same_value(parsed, pair[0], pair[1]):
        return call, call, pair[0], False
    return None


def _collect_all_candidates(parsed: ParsedFile, calls: list[Node]) -> list[tuple[Node, Node, Node, bool]]:
    return [hit for call in calls if (hit := _candidate_for_call(parsed, call)) is not None]


def typescript_dependent_assertions(parsed: ParsedFile) -> Iterator[tuple[Node, str]]:
    calls = parsed.nodes_by_type.get("call_expression")
    if calls is None:
        return
    text = parsed.text
    has_assert = "assert" in text and any(marker in text for marker in ASSERT_SOURCE_MARKERS)
    candidates = _collect_all_candidates(parsed, calls) if has_assert else _collect_matcher_candidates(parsed)
    if not candidates:
        return
    tests = script_tests(parsed)
    in_tests = {node.id for node in nodes_in_spans([item[0] for item in candidates], tests.callbacks)}
    for call, target, left, is_expect in candidates:
        allowed = EXPECT if is_expect else ASSERT_METHODS
        if call.id in in_tests and tests.resolution.qualified(target) in allowed:
            yield call, f"both sides of the assertion are the same expression '{parsed.text_of(left)}'"
