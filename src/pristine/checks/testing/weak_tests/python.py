from collections import defaultdict
from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.testing.weak_tests import shared as sh
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import ParsedFile, line_of
from pristine.syntax.python_calls import import_bindings, qualified_callee
from pristine.syntax.python_scopes import ancestors
from pristine.syntax.python_tests import is_python_test_module

PAIR_SIZE = 2
PYTEST_ASSERTION_CALLS = frozenset({"pytest.raises", "pytest.warns", "pytest.fail"})
HELPER_PREFIXES = ("assert_", "expect_")
GUARD_KINDS = frozenset({"if_statement", "for_statement", "while_statement"})
MOCK_ASSERT_METHODS = frozenset(
    {"assert_called", "assert_called_once", "assert_called_with", "assert_called_once_with", "assert_any_call"}
    | {"assert_has_calls", "assert_not_called", "assert_awaited", "assert_awaited_once"}
    | {"assert_awaited_with", "assert_awaited_once_with"}
)
EMPTY_FIX = "assert observable outputs, state transitions, or expected errors"


class _PyEvidence:
    def __init__(self) -> None:
        self.asserts: dict[int, list[Node]] = defaultdict(list)
        self.direct: dict[int, list[Node]] = defaultdict(list)
        self.mocks: dict[int, list[Node]] = defaultdict(list)
        self.others: dict[int, list[tuple[Node, str]]] = defaultdict(list)


def _pytest_assertion_callees(bindings: dict[str, str]) -> frozenset[str]:
    callees = {call for call in PYTEST_ASSERTION_CALLS if bindings.get("pytest", "pytest") == "pytest"}
    for local, target in bindings.items():
        if target == "pytest":
            callees.update((f"{local}.raises", f"{local}.warns", f"{local}.fail"))
        elif target in PYTEST_ASSERTION_CALLS:
            callees.add(local)
    return frozenset(callees)


def _direct_kind(callee: str, pytest_callees: frozenset[str]) -> str | None:
    if callee in pytest_callees:
        return "direct"
    if "assert" not in callee and "expect" not in callee and not callee.endswith(".fail"):
        return None
    dot = callee.rfind(".")
    method = callee if dot == -1 else callee[dot + 1 :]
    if method in MOCK_ASSERT_METHODS:
        return "mock"
    if callee.startswith("self.") and (method.startswith("assert") or method == "fail"):
        return "direct"
    return "direct" if method.lstrip("_").startswith(HELPER_PREFIXES) else None


def _enclosing_fn_ids(node: Node) -> list[int]:
    return [holder.id for holder in ancestors(node) if holder.type == "function_definition"]


def _direct_enclosing_class(function: Node) -> Node | None:
    parent = function.parent
    stmt = parent if parent is not None and parent.type == "decorated_definition" else function
    box = stmt.parent
    return box.parent if box and box.type == "block" and box.parent and box.parent.type == "class_definition" else None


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


def _is_trivial_len_check(parsed: ParsedFile, operators: list[str], left: Node, right: Node) -> bool:
    if left.type != "call" or sh.fast_callee(parsed, left) != "len":
        return False
    right_text = (parsed.text_of(right) or "").replace(" ", "")
    return (operators == [">="] and right_text == "0") or (operators == [">"] and right_text == "-1")


def _is_existence_only_assert(parsed: ParsedFile, statement: Node) -> bool:
    if not statement.named_child_count:
        return False
    condition = statement.named_children[0]
    while condition.type == "parenthesized_expression" and condition.named_child_count == 1:
        condition = condition.named_children[0]
    if condition.type in {"identifier", "true"}:
        return True
    if condition.type != "comparison_operator" or condition.named_child_count != PAIR_SIZE:
        return False
    operators = [child.type for child in condition.children if not child.is_named]
    left, right = condition.named_children
    if operators == ["is not"] and right.type == "none":
        return True
    if operators == ["=="] and left.type == "identifier" and right.type == "identifier":
        return parsed.text_of(left) == parsed.text_of(right)
    return _is_trivial_len_check(parsed, operators, left, right)


def _is_fixture_decorated(parsed: ParsedFile, function: Node, bindings: dict[str, str]) -> bool:
    parent = function.parent
    if parent is None or parent.type != "decorated_definition":
        return False
    for child in parent.named_children:
        if child.type != "decorator" or not child.named_child_count:
            continue
        expr = child.named_children[0]
        raw = sh.fast_callee(parsed, expr) if expr.type == "call" else (parsed.text_of(expr) or "")
        qualified = qualified_callee(raw, bindings) or raw
        if qualified in {"pytest.fixture", "pytest_asyncio.fixture"} or raw.rsplit(".", 1)[-1] == "fixture":
            return True
    return False


def _record_call(
    ev: _PyEvidence, call: Node, callee: str, pytest_callees: frozenset[str], candidate_helpers: set[str]
) -> None:
    if callee in candidate_helpers:
        for owner in _enclosing_fn_ids(call):
            ev.others[owner].append((call, callee))
        return
    kind = _direct_kind(callee, pytest_callees)
    if kind is not None:
        bucket = ev.direct if kind == "direct" else ev.mocks
        for owner in _enclosing_fn_ids(call):
            bucket[owner].append(call)


def _index_evidence(parsed: ParsedFile, pytest_callees: frozenset[str], candidate_helpers: set[str]) -> _PyEvidence:
    ev = _PyEvidence()
    for stmt in parsed.nodes_of("assert_statement"):
        for owner in _enclosing_fn_ids(stmt):
            ev.asserts[owner].append(stmt)
    for call in parsed.nodes_of("call"):
        _record_call(ev, call, sh.fast_callee(parsed, call), pytest_callees, candidate_helpers)
    return ev


def _local_helpers(functions: list[tuple[Node, str]], ev: _PyEvidence) -> tuple[set[str], dict[int, set[str]]]:
    module_helpers, class_helpers = set[str](), defaultdict[int, set[str]](set)
    for fn, fn_name in functions:
        if (
            not fn_name
            or fn_name.startswith("test_")
            or (fn.id not in ev.asserts and fn.id not in ev.direct and fn.id not in ev.mocks)
        ):
            continue
        cls = _direct_enclosing_class(fn)
        (class_helpers[cls.id] if cls is not None else module_helpers).add(f"self.{fn_name}" if cls else fn_name)
    return module_helpers, class_helpers


def _evaluate_test(parsed: ParsedFile, fn: Node, name: str, ev: _PyEvidence, asserting: set[str]) -> Finding | None:
    asserts, direct, mocks = ev.asserts.get(fn.id, []), ev.direct.get(fn.id, []), ev.mocks.get(fn.id, [])
    non_mock = [*direct, *(node for node, callee in ev.others.get(fn.id, []) if callee in asserting)]
    all_nodes = [*asserts, *non_mock, *mocks]
    if not all_nodes:
        msg = f"test '{name}' has no assertions; {EMPTY_FIX}"
        return Finding(parsed.path, line_of(fn), sh.CHECK_ID, Severity.ERROR, msg)
    if asserts and not non_mock and not mocks and all(_is_existence_only_assert(parsed, s) for s in asserts):
        msg = f"test '{name}' only asserts existence or truthiness; {sh.WEAK_FIX}"
        return Finding(parsed.path, line_of(fn), sh.CHECK_ID, Severity.WARNING, msg)
    if mocks and not asserts and not non_mock:
        msg = f"test '{name}' only asserts mock calls; {sh.MOCK_ONLY_FIX}"
        return Finding(parsed.path, line_of(fn), sh.CHECK_ID, Severity.WARNING, msg)
    if all(sh.is_guarded(node, fn.id, GUARD_KINDS) for node in all_nodes):
        msg = f"test '{name}' guards every assertion inside a conditional or loop; {sh.GUARDED_FIX}"
        return Finding(parsed.path, line_of(fn), sh.CHECK_ID, Severity.WARNING, msg)
    return None


def python_weak_tests(parsed: ParsedFile) -> Iterator[Finding]:
    name = parsed.pure_path.name
    if not (name.startswith("test_") or name.endswith("_test.py")) or not is_python_test_module(parsed):
        return
    fns = [(fn, parsed.text_of(fn.child_by_field_name("name")) or "") for fn in parsed.nodes_of("function_definition")]
    bindings = import_bindings(parsed)
    targets = [
        (fn, n, owned[1])
        for fn, n in fns
        if (owned := _test_owner(parsed, fn, n))[0] and not _is_fixture_decorated(parsed, fn, bindings)
    ]
    if not targets:
        return
    helpers = {f"self.{n}" if _direct_enclosing_class(fn) else n for fn, n in fns if n and not n.startswith("test_")}
    ev = _index_evidence(parsed, _pytest_assertion_callees(bindings), helpers)
    module_helpers, class_helpers = _local_helpers(fns, ev)
    for fn, fn_name, owner_cls in targets:
        asserting = module_helpers | (class_helpers[owner_cls.id] if owner_cls is not None else set())
        if (finding := _evaluate_test(parsed, fn, fn_name, ev, asserting)) is not None:
            yield finding
