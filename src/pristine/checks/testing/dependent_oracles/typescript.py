from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.testing.script_scopes import ScriptResolution, nodes_in_spans, script_tests
from pristine.syntax.parsing import ParsedFile, all_nodes, node_text

PAIR_SIZE = 2
EXPECT = frozenset({"expect", "vitest.expect", "@jest/globals.expect"})
MATCHERS = frozenset({"toBe", "toEqual"})
COMPARISONS = frozenset({"equal", "strictEqual"})
ASSERT_METHODS = frozenset(
    f"{m}.{c}" for m in ("assert", "assert/strict", "node:assert", "node:assert/strict") for c in COMPARISONS
)
LITERALS = frozenset(
    {"number", "string", "string_fragment", "escape_sequence", "true", "false", "null", "undefined"}
    | {"unary_expression", "parenthesized_expression", "array", "object", "pair", "property_identifier"}
)


def unwrap(node: Node) -> Node:
    return (
        unwrap(node.named_children[0])
        if node.type == "parenthesized_expression" and node.named_child_count == 1
        else node
    )


def operands(call: Node, arguments: list[Node], resolution: ScriptResolution) -> tuple[Node, Node, bool] | None:
    fn = call.child_by_field_name("function")
    if fn is None:
        return None
    prop = node_text(fn.child_by_field_name("property"))
    if prop in MATCHERS:
        recv = fn.child_by_field_name("object")
        if (
            recv is None
            or recv.type != "call_expression"
            or len(arguments) != 1
            or resolution.qualified(recv) not in EXPECT
        ):
            return None
        expected = recv.child_by_field_name("arguments")
        if expected is None or expected.named_child_count != 1:
            return None
        return unwrap(expected.named_children[0]), unwrap(arguments[0]), prop == "toEqual"
    if (
        (prop is None or prop in COMPARISONS)
        and len(arguments) >= PAIR_SIZE
        and resolution.qualified(call) in ASSERT_METHODS
    ):
        return unwrap(arguments[0]), unwrap(arguments[1]), False
    return None


def _literal_tokens(side: Node) -> list[tuple[str, str | None]]:
    return [
        (n.type, node_text(n.child_by_field_name("operator")) or (node_text(n) if not n.named_child_count else None))
        for n in all_nodes(side)
    ]


def same_value(left: Node, right: Node) -> bool:
    if left.type == right.type == "identifier":
        return node_text(left) == node_text(right)
    if any(node.type not in LITERALS for side in (left, right) for node in all_nodes(side)):
        return False
    return _literal_tokens(left) == _literal_tokens(right)


def typescript_dependent_assertions(parsed: ParsedFile) -> Iterator[tuple[Node, str]]:
    tests = script_tests(parsed)
    for call in nodes_in_spans(parsed.nodes_of("call_expression"), tests.callbacks):
        args = call.child_by_field_name("arguments")
        found = None if args is None else operands(call, args.named_children, tests.resolution)
        if (
            found is not None
            and (found[2] or found[0].type not in {"array", "object"})
            and same_value(found[0], found[1])
        ):
            yield call, f"both sides of the assertion are the same expression '{node_text(found[0])}'"
