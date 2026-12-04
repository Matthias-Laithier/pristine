from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.testing.script_scopes import script_tests
from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, all_nodes, line_of, node_text

CHECK_ID = "TEST-7"
EXISTENCE_MATCHERS = frozenset({"toBeDefined", "toBeTruthy"})
NEGATED_EXISTENCE_MATCHERS = frozenset({"toBeNull", "toBeUndefined"})
EXPECT_CALLEES = frozenset({"expect", "expect.soft", "expect.poll", "expect.element"})
HELPER_PREFIXES = ("assert", "expect")
EMPTY_FIX = "assert observable outputs, state transitions, or thrown errors"
WEAK_FIX = "assert the expected value or contract invariant instead of bare existence or truthiness"


def _expect_matcher_chain(expect_call: Node) -> list[str]:
    chain: list[str] = []
    current = expect_call
    while current.parent is not None and current.parent.type == "member_expression":
        member = current.parent
        prop = node_text(member.child_by_field_name("property"))
        if prop is not None:
            chain.append(prop)
        current = member.parent if member.parent is not None and member.parent.type == "call_expression" else member
    return chain


def _is_existence_matcher(chain: list[str]) -> bool:
    if not chain:
        return False
    matcher = chain[-1]
    if matcher in EXISTENCE_MATCHERS and "not" not in chain:
        return True
    return matcher in NEGATED_EXISTENCE_MATCHERS and "not" in chain


def _is_helper_assertion(callee: str, asserting_locals: set[str]) -> bool:
    if callee in asserting_locals:
        return True
    name = callee.rsplit(".", 1)[-1].lstrip("_")
    if name in {"assert", "expect"}:
        return False
    return any(name.startswith(prefix) and len(name) > len(prefix) for prefix in HELPER_PREFIXES)


def _all_calls(root: Node) -> Iterator[Node]:
    for node in all_nodes(root):
        if node.type == "call_expression":
            yield node


def _body_asserts(node: Node) -> bool:
    return any(
        (callee := callee_of(call)) in EXPECT_CALLEES or callee == "assert" or callee.startswith("assert.")
        for call in _all_calls(node)
    )


def _local_asserting_helpers(parsed: ParsedFile) -> set[str]:
    helpers: set[str] = set()
    for node in parsed.nodes_of("function_declaration", "variable_declarator"):
        name_node = node.child_by_field_name("name")
        body_owner = node if node.type == "function_declaration" else node.child_by_field_name("value")
        name = node_text(name_node) if name_node is not None and name_node.type == "identifier" else None
        is_fn = body_owner is not None and body_owner.type in {
            "function_declaration",
            "arrow_function",
            "function_expression",
        }
        if name is not None and is_fn and _body_asserts(body_owner):
            helpers.add(name)
    return helpers


def _callback_finding(parsed: ParsedFile, callback: Node, asserting_locals: set[str]) -> Finding | None:
    expect_chains: list[list[str]] = []
    has_other_assertion = False
    for call in _all_calls(callback):
        callee = callee_of(call)
        if callee in EXPECT_CALLEES:
            expect_chains.append(_expect_matcher_chain(call))
        elif callee == "assert" or callee.startswith("assert.") or _is_helper_assertion(callee, asserting_locals):
            has_other_assertion = True
    if not expect_chains and not has_other_assertion:
        return Finding(parsed.path, line_of(callback), CHECK_ID, Severity.ERROR, f"test has no assertions; {EMPTY_FIX}")
    if expect_chains and not has_other_assertion and all(_is_existence_matcher(chain) for chain in expect_chains):
        message = f"test only asserts existence or truthiness; {WEAK_FIX}"
        return Finding(parsed.path, line_of(callback), CHECK_ID, Severity.WARNING, message)
    return None


def script_weak_tests(parsed: ParsedFile) -> Iterator[Finding]:
    callbacks = script_tests(parsed).callbacks
    if not callbacks:
        return
    asserting_locals = _local_asserting_helpers(parsed)
    for callback in callbacks:
        finding = _callback_finding(parsed, callback, asserting_locals)
        if finding is not None:
            yield finding
