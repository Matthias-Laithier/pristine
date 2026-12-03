from collections.abc import Iterator
from pathlib import PurePath

lazy from tree_sitter import Node

from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, all_nodes, line_of, node_text
from pristine.syntax.python_calls import import_bindings, qualified_callee
from pristine.syntax.python_tests import is_python_test_module, is_test_definition

CHECK_ID = "TEST-7"
PAIR_SIZE = 2
PYTEST_ASSERTION_CALLS = frozenset({"pytest.raises", "pytest.warns", "pytest.fail"})
HELPER_PREFIXES = ("assert_", "expect_")
MOCK_ASSERT_METHODS = frozenset(
    {
        "assert_called",
        "assert_called_once",
        "assert_called_with",
        "assert_called_once_with",
        "assert_any_call",
        "assert_has_calls",
        "assert_not_called",
        "assert_awaited",
        "assert_awaited_once",
        "assert_awaited_with",
        "assert_awaited_once_with",
    }
)
EMPTY_FIX = "assert observable outputs, state transitions, or expected errors"
WEAK_FIX = "assert the expected value or contract invariant instead of bare existence or truthiness"


def _unwrap(node: Node) -> Node:
    while node.type == "parenthesized_expression" and len(node.named_children) == 1:
        node = node.named_children[0]
    return node


def _is_assertion_call(call: Node, bindings: dict[str, str], asserting_locals: set[str]) -> bool:
    callee = callee_of(call)
    if callee in asserting_locals:
        return True
    qualified = qualified_callee(callee, bindings) or callee
    if qualified in PYTEST_ASSERTION_CALLS:
        return True
    method = callee.rsplit(".", 1)[-1]
    if callee.startswith("self.") and (method.startswith("assert") or method == "fail"):
        return True
    return method in MOCK_ASSERT_METHODS or method.lstrip("_").startswith(HELPER_PREFIXES)


def _local_asserting_helpers(parsed: ParsedFile, bindings: dict[str, str]) -> set[str]:
    helpers: set[str] = set()
    for function in parsed.nodes_of("function_definition"):
        if is_test_definition(function):
            continue
        name = node_text(function.child_by_field_name("name"))
        if name is None:
            continue
        has_assert = any(
            node.type == "assert_statement" or (node.type == "call" and _is_assertion_call(node, bindings, set()))
            for node in all_nodes(function)
        )
        if has_assert:
            helpers.add(name)
    return helpers


def _is_existence_only_assert(statement: Node) -> bool:
    if not statement.named_children:
        return False
    condition = _unwrap(statement.named_children[0])
    if condition.type == "identifier":
        return True
    if condition.type != "comparison_operator" or len(condition.named_children) != PAIR_SIZE:
        return False
    operators = [child.type for child in condition.children if not child.is_named]
    left, right = condition.named_children
    if operators == ["is not"] and right.type == "none":
        return True
    return (
        operators == [">="]
        and left.type == "call"
        and callee_of(left) == "len"
        and right.type == "integer"
        and node_text(right) == "0"
    )


def _test_finding(
    parsed: ParsedFile, function: Node, bindings: dict[str, str], asserting_locals: set[str]
) -> Finding | None:
    name = node_text(function.child_by_field_name("name")) or "<test>"
    asserts = [node for node in all_nodes(function) if node.type == "assert_statement"]
    has_call_assertion = any(
        node.type == "call" and _is_assertion_call(node, bindings, asserting_locals) for node in all_nodes(function)
    )
    if not asserts and not has_call_assertion:
        return Finding(
            parsed.path, line_of(function), CHECK_ID, Severity.ERROR, f"test '{name}' has no assertions; {EMPTY_FIX}"
        )
    if asserts and not has_call_assertion and all(_is_existence_only_assert(stmt) for stmt in asserts):
        message = f"test '{name}' only asserts existence or truthiness; {WEAK_FIX}"
        return Finding(parsed.path, line_of(function), CHECK_ID, Severity.WARNING, message)
    return None


def _is_test_filename(path: str) -> bool:
    name = PurePath(path).name
    return name.startswith("test_") or name.endswith("_test.py")


def _is_fixture_decorated(function: Node, bindings: dict[str, str]) -> bool:
    parent = function.parent
    if parent is None or parent.type != "decorated_definition":
        return False
    for child in parent.named_children:
        if child.type != "decorator" or not child.named_children:
            continue
        expr = child.named_children[0]
        raw = callee_of(expr) if expr.type == "call" else (node_text(expr) or "")
        qualified = qualified_callee(raw, bindings) or raw
        if qualified in {"pytest.fixture", "pytest_asyncio.fixture"} or raw.rsplit(".", 1)[-1] == "fixture":
            return True
    return False


def python_weak_tests(parsed: ParsedFile) -> Iterator[Finding]:
    if not is_python_test_module(parsed) or not _is_test_filename(parsed.path):
        return
    bindings = import_bindings(parsed)
    asserting_locals = _local_asserting_helpers(parsed, bindings)
    for function in parsed.nodes_of("function_definition"):
        if not is_test_definition(function) or _is_fixture_decorated(function, bindings):
            continue
        finding = _test_finding(parsed, function, bindings, asserting_locals)
        if finding is not None:
            yield finding
