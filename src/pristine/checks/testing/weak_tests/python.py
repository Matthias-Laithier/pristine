from collections import defaultdict
from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of, node_text
from pristine.syntax.python_calls import import_bindings, qualified_callee
from pristine.syntax.python_scopes import ancestors, enclosing_functions
from pristine.syntax.python_tests import is_python_test_module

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
    while node.type == "parenthesized_expression" and node.named_child_count == 1:
        node = node.named_children[0]
    return node


def _is_direct_assertion_callee(callee: str, bindings: dict[str, str]) -> bool:
    if (qualified_callee(callee, bindings) or callee) in PYTEST_ASSERTION_CALLS:
        return True
    method = callee.rsplit(".", 1)[-1]
    if callee.startswith("self.") and (method.startswith("assert") or method == "fail"):
        return True
    return method in MOCK_ASSERT_METHODS or method.lstrip("_").startswith(HELPER_PREFIXES)


def _direct_enclosing_class(function: Node) -> Node | None:
    stmt = (
        function.parent if function.parent is not None and function.parent.type == "decorated_definition" else function
    )
    container = stmt.parent
    if (
        container is not None
        and container.type == "block"
        and container.parent is not None
        and container.parent.type == "class_definition"
    ):
        return container.parent
    return None


def _test_owner(function: Node, name: str) -> tuple[bool, Node | None]:
    if not name.startswith("test_"):
        return False, None
    stmt = (
        function.parent if function.parent is not None and function.parent.type == "decorated_definition" else function
    )
    if stmt.parent is not None and stmt.parent.type == "module":
        return True, None
    cls = _direct_enclosing_class(function)
    if cls is None or any(holder.type == "function_definition" for holder in ancestors(cls)):
        return False, None
    cls_name = node_text(cls.child_by_field_name("name")) or ""
    return (True, cls) if cls_name.startswith("Test") or cls_name.endswith("TestCase") else (False, None)


def _is_existence_only_assert(statement: Node) -> bool:
    if not statement.named_child_count:
        return False
    condition = _unwrap(statement.named_children[0])
    if condition.type == "identifier":
        return True
    if condition.type != "comparison_operator" or condition.named_child_count != PAIR_SIZE:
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


def _is_fixture_decorated(function: Node, bindings: dict[str, str]) -> bool:
    parent = function.parent
    if parent is None or parent.type != "decorated_definition":
        return False
    for child in parent.named_children:
        if child.type != "decorator" or not child.named_child_count:
            continue
        expr = child.named_children[0]
        raw = callee_of(expr) if expr.type == "call" else (node_text(expr) or "")
        qualified = qualified_callee(raw, bindings) or raw
        if qualified in {"pytest.fixture", "pytest_asyncio.fixture"} or raw.rsplit(".", 1)[-1] == "fixture":
            return True
    return False


def _index_function_evidence(
    parsed: ParsedFile, bindings: dict[str, str]
) -> tuple[dict[int, list[Node]], set[int], dict[int, set[str]]]:
    asserts_by_fn: dict[int, list[Node]] = defaultdict(list)
    for stmt in parsed.nodes_of("assert_statement"):
        for fn in enclosing_functions(stmt):
            asserts_by_fn[fn.id].append(stmt)
    direct_call_fns: set[int] = set()
    other_callees: dict[int, set[str]] = defaultdict(set)
    for call in parsed.nodes_of("call"):
        callee = callee_of(call)
        owners = [fn.id for fn in enclosing_functions(call)]
        if _is_direct_assertion_callee(callee, bindings):
            direct_call_fns.update(owners)
            continue
        for owner in owners:
            other_callees[owner].add(callee)
    return asserts_by_fn, direct_call_fns, other_callees


def _local_helpers(
    functions: list[tuple[Node, str]], asserts_by_fn: dict[int, list[Node]], direct_call_fns: set[int]
) -> tuple[set[str], dict[int, set[str]]]:
    module_helpers: set[str] = set()
    class_helpers: dict[int, set[str]] = defaultdict(set)
    for fn, fn_name in functions:
        if not fn_name or fn_name.startswith("test_") or (fn.id not in asserts_by_fn and fn.id not in direct_call_fns):
            continue
        cls = _direct_enclosing_class(fn)
        if cls is not None:
            class_helpers[cls.id].add(f"self.{fn_name}")
        else:
            module_helpers.add(fn_name)
    return module_helpers, class_helpers


def _evaluate_test(path: str, fn: Node, fn_name: str, asserts: list[Node], *, has_call: bool) -> Finding | None:
    if not asserts and not has_call:
        return Finding(path, line_of(fn), CHECK_ID, Severity.ERROR, f"test '{fn_name}' has no assertions; {EMPTY_FIX}")
    if asserts and not has_call and all(_is_existence_only_assert(stmt) for stmt in asserts):
        message = f"test '{fn_name}' only asserts existence or truthiness; {WEAK_FIX}"
        return Finding(path, line_of(fn), CHECK_ID, Severity.WARNING, message)
    return None


def python_weak_tests(parsed: ParsedFile) -> Iterator[Finding]:
    name = parsed.pure_path.name
    if not (name.startswith("test_") or name.endswith("_test.py")) or not is_python_test_module(parsed):
        return
    bindings = import_bindings(parsed)
    asserts_by_fn, direct_call_fns, other_callees = _index_function_evidence(parsed, bindings)
    functions = [
        (fn, parsed.text_of(fn.child_by_field_name("name")) or "") for fn in parsed.nodes_of("function_definition")
    ]
    module_helpers, class_helpers = _local_helpers(functions, asserts_by_fn, direct_call_fns)
    for fn, fn_name in functions:
        is_test, owner_cls = _test_owner(fn, fn_name)
        if not is_test or _is_fixture_decorated(fn, bindings):
            continue
        asserting_locals = module_helpers | (class_helpers[owner_cls.id] if owner_cls is not None else set())
        has_call = fn.id in direct_call_fns or not asserting_locals.isdisjoint(other_callees.get(fn.id, ()))
        finding = _evaluate_test(parsed.path, fn, fn_name, asserts_by_fn.get(fn.id, []), has_call=has_call)
        if finding is not None:
            yield finding
