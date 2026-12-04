from collections import defaultdict
from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import ParsedFile, line_of
from pristine.syntax.python_calls import import_bindings, qualified_callee
from pristine.syntax.python_scopes import ancestors
from pristine.syntax.python_tests import is_python_test_module

CHECK_ID = "TEST-7"
PAIR_SIZE = 2
PYTEST_ASSERTION_CALLS = frozenset({"pytest.raises", "pytest.warns", "pytest.fail"})
HELPER_PREFIXES = ("assert_", "expect_")
MOCK_ASSERT_METHODS = frozenset(
    {"assert_called", "assert_called_once", "assert_called_with", "assert_called_once_with", "assert_any_call"}
    | {"assert_has_calls", "assert_not_called", "assert_awaited", "assert_awaited_once"}
    | {"assert_awaited_with", "assert_awaited_once_with"}
)
EMPTY_FIX = "assert observable outputs, state transitions, or expected errors"
WEAK_FIX = "assert the expected value or contract invariant instead of bare existence or truthiness"


def _fast_callee(parsed: ParsedFile, call: Node) -> str:
    text = parsed.text_of(call.child_by_field_name("function")) or ""
    return "".join(text.split()) if (" " in text or "\n" in text or "\t" in text or "\r" in text) else text


def _unwrap(node: Node) -> Node:
    while node.type == "parenthesized_expression" and node.named_child_count == 1:
        node = node.named_children[0]
    return node


def _pytest_assertion_callees(bindings: dict[str, str]) -> frozenset[str]:
    callees = {call for call in PYTEST_ASSERTION_CALLS if bindings.get("pytest", "pytest") == "pytest"}
    for local, target in bindings.items():
        if target == "pytest":
            callees.update((f"{local}.raises", f"{local}.warns", f"{local}.fail"))
        elif target in PYTEST_ASSERTION_CALLS:
            callees.add(local)
    return frozenset(callees)


def _is_direct_assertion_callee(callee: str, pytest_callees: frozenset[str]) -> bool:
    if callee in pytest_callees:
        return True
    if "assert" not in callee and "expect" not in callee and not callee.endswith(".fail"):
        return False
    dot = callee.rfind(".")
    method = callee if dot == -1 else callee[dot + 1 :]
    if callee.startswith("self.") and (method.startswith("assert") or method == "fail"):
        return True
    return method in MOCK_ASSERT_METHODS or method.lstrip("_").startswith(HELPER_PREFIXES)


def _enclosing_fn_ids(node: Node) -> list[int]:
    ids: list[int] = []
    parent = node.parent
    while parent is not None:
        if parent.type == "function_definition":
            ids.append(parent.id)
        parent = parent.parent
    return ids


def _direct_enclosing_class(function: Node) -> Node | None:
    parent = function.parent
    stmt = parent if parent is not None and parent.type == "decorated_definition" else function
    box = stmt.parent
    return (
        box.parent
        if box is not None and box.type == "block" and box.parent and box.parent.type == "class_definition"
        else None
    )


def _test_owner(parsed: ParsedFile, function: Node, name: str) -> tuple[bool, Node | None]:
    if not name.startswith("test_"):
        return False, None
    parent = function.parent
    stmt = parent if parent is not None and parent.type == "decorated_definition" else function
    if stmt.parent is not None and stmt.parent.type == "module":
        return True, None
    cls = _direct_enclosing_class(function)
    if cls is None or any(holder.type == "function_definition" for holder in ancestors(cls)):
        return False, None
    cls_name = parsed.text_of(cls.child_by_field_name("name")) or ""
    return (True, cls) if cls_name.startswith("Test") or cls_name.endswith("TestCase") else (False, None)


def _is_existence_only_assert(parsed: ParsedFile, statement: Node) -> bool:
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
        and _fast_callee(parsed, left) == "len"
        and right.type == "integer"
        and parsed.text_of(right) == "0"
    )


def _is_fixture_decorated(parsed: ParsedFile, function: Node, bindings: dict[str, str]) -> bool:
    parent = function.parent
    if parent is None or parent.type != "decorated_definition":
        return False
    for child in parent.named_children:
        if child.type != "decorator" or not child.named_child_count:
            continue
        expr = child.named_children[0]
        raw = _fast_callee(parsed, expr) if expr.type == "call" else (parsed.text_of(expr) or "")
        qualified = qualified_callee(raw, bindings) or raw
        if qualified in {"pytest.fixture", "pytest_asyncio.fixture"} or raw.rsplit(".", 1)[-1] == "fixture":
            return True
    return False


def _index_function_evidence(
    parsed: ParsedFile, pytest_callees: frozenset[str], candidate_helpers: set[str]
) -> tuple[dict[int, list[Node]], set[int], dict[int, set[str]]]:
    asserts_by_fn: dict[int, list[Node]] = defaultdict(list)
    for stmt in parsed.nodes_of("assert_statement"):
        for owner in _enclosing_fn_ids(stmt):
            asserts_by_fn[owner].append(stmt)
    direct, others = set[int](), defaultdict[int, set[str]](set)
    for call in parsed.nodes_of("call"):
        callee = _fast_callee(parsed, call)
        if _is_direct_assertion_callee(callee, pytest_callees):
            direct.update(_enclosing_fn_ids(call))
            continue
        if callee not in candidate_helpers:
            continue
        for owner in _enclosing_fn_ids(call):
            others[owner].add(callee)
    return asserts_by_fn, direct, others


def _local_helpers(
    functions: list[tuple[Node, str]], asserts_by_fn: dict[int, list[Node]], direct_call_fns: set[int]
) -> tuple[set[str], dict[int, set[str]]]:
    module_helpers, class_helpers = set[str](), defaultdict[int, set[str]](set)
    for fn, fn_name in functions:
        if not fn_name or fn_name.startswith("test_") or (fn.id not in asserts_by_fn and fn.id not in direct_call_fns):
            continue
        cls = _direct_enclosing_class(fn)
        (class_helpers[cls.id] if cls is not None else module_helpers).add(f"self.{fn_name}" if cls else fn_name)
    return module_helpers, class_helpers


def _evaluate_test(parsed: ParsedFile, fn: Node, name: str, asserts: list[Node], *, has_call: bool) -> Finding | None:
    if not asserts and not has_call:
        return Finding(
            parsed.path, line_of(fn), CHECK_ID, Severity.ERROR, f"test '{name}' has no assertions; {EMPTY_FIX}"
        )
    if asserts and not has_call and all(_is_existence_only_assert(parsed, stmt) for stmt in asserts):
        msg = f"test '{name}' only asserts existence or truthiness; {WEAK_FIX}"
        return Finding(parsed.path, line_of(fn), CHECK_ID, Severity.WARNING, msg)
    return None


def _test_targets(
    parsed: ParsedFile, fns: list[tuple[Node, str]], bindings: dict[str, str]
) -> list[tuple[Node, str, Node | None]]:
    return [
        (fn, name, owned[1])
        for fn, name in fns
        if (owned := _test_owner(parsed, fn, name))[0] and not _is_fixture_decorated(parsed, fn, bindings)
    ]


def python_weak_tests(parsed: ParsedFile) -> Iterator[Finding]:
    name = parsed.pure_path.name
    if not (name.startswith("test_") or name.endswith("_test.py")) or not is_python_test_module(parsed):
        return
    fns = [(fn, parsed.text_of(fn.child_by_field_name("name")) or "") for fn in parsed.nodes_of("function_definition")]
    bindings = import_bindings(parsed)
    if not (targets := _test_targets(parsed, fns, bindings)):
        return
    helpers = {f"self.{n}" if _direct_enclosing_class(fn) else n for fn, n in fns if n and not n.startswith("test_")}
    asserts, direct, others = _index_function_evidence(parsed, _pytest_assertion_callees(bindings), helpers)
    module_helpers, class_helpers = _local_helpers(fns, asserts, direct)
    for fn, fn_name, owner_cls in targets:
        asserting = module_helpers | (class_helpers[owner_cls.id] if owner_cls is not None else set())
        has_call = fn.id in direct or not asserting.isdisjoint(others.get(fn.id, ()))
        finding = _evaluate_test(parsed, fn, fn_name, asserts.get(fn.id, []), has_call=has_call)
        if finding is not None:
            yield finding
