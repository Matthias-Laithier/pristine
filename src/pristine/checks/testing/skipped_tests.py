from collections.abc import Iterator
from pathlib import PurePath

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.checks.testing.script_scopes import script_tests
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.calls import callee_of, calls_of
from pristine.syntax.parsing import ParsedFile, all_nodes, line_of, node_text
from pristine.syntax.python_calls import import_bindings, qualified_callee
from pristine.syntax.python_tests import is_python_test_module, is_test_definition

CHECK_ID = "TEST-6"
PYTHON_SKIP_DECORATORS = frozenset({"pytest.mark.skip", "unittest.skip"})
PYTHON_SKIPIF_DECORATORS = frozenset({"pytest.mark.skipif", "unittest.skipIf"})
PYTHON_FIXTURE_DECORATORS = frozenset({"pytest.fixture"})
PYTHON_SKIP_CALLS = frozenset({"pytest.skip", "self.skipTest"})
SCRIPT_SKIP_CALLEES = frozenset(
    {
        *(f"{b}.skip{s}" for b in ("test", "it", "describe") for s in ("", ".each")),
        "test.todo",
        "it.todo",
        "xit",
        "xtest",
        "xdescribe",
    }
)
SCRIPT_ONLY_CALLEES = frozenset(
    {*(f"{b}.only{s}" for b in ("test", "it", "describe") for s in ("", ".each")), "fit", "fdescribe"}
)
SCRIPT_BRANCH_KINDS = frozenset({"if_statement", "ternary_expression", "switch_statement"})
SCRIPT_TEST_SUFFIXES = tuple(
    f".{kind}.{ext}" for kind in ("test", "spec") for ext in ("ts", "tsx", "js", "jsx", "mts", "cts")
)
REQUIRED_TEXT = {
    "python": ("skip",),
    **dict.fromkeys(SCRIPT_LANGUAGES, ("skip", "todo", "xit", "xtest", "xdescribe", "only", "fit", "fdescribe")),
}
SKIP_FIX = "fix the test or remove it instead of skipping it silently"
ONLY_FIX = "remove focus markers so the rest of the test suite is not skipped"


def _decorator_expr(decorator: Node) -> Node | None:
    return decorator.named_children[0] if decorator.named_children else None


def _decorator_name(decorator: Node, bindings: dict[str, str]) -> str:
    expr = _decorator_expr(decorator)
    if expr is None:
        return ""
    raw = callee_of(expr) if expr.type == "call" else (node_text(expr) or "")
    return qualified_callee(raw, bindings) or raw


def _is_always_true_skipif(decorator: Node, bindings: dict[str, str]) -> bool:
    if _decorator_name(decorator, bindings) not in PYTHON_SKIPIF_DECORATORS:
        return False
    expr = _decorator_expr(decorator)
    if expr is None or expr.type != "call":
        return False
    args = expr.child_by_field_name("arguments")
    first = args.named_children[0] if args is not None and args.named_children else None
    return first is not None and first.type == "true"


def _has_fixture_decorator(function: Node, bindings: dict[str, str]) -> bool:
    parent = function.parent
    if parent is None or parent.type != "decorated_definition":
        return False
    return any(
        _decorator_name(child, bindings) in PYTHON_FIXTURE_DECORATORS
        for child in parent.named_children
        if child.type == "decorator"
    )


def _direct_body_calls(function: Node) -> Iterator[Node]:
    body = function.child_by_field_name("body")
    if body is None:
        return
    for statement in body.named_children:
        target = (
            statement.named_children[0]
            if statement.type == "expression_statement" and statement.named_children
            else statement
        )
        if target.type == "call":
            yield target


def _function_skip_findings(parsed: ParsedFile, function: Node, bindings: dict[str, str]) -> Iterator[Finding]:
    for call in _direct_body_calls(function):
        callee = callee_of(call)
        qualified = qualified_callee(callee, bindings) or callee
        if qualified in PYTHON_SKIP_CALLS or callee in PYTHON_SKIP_CALLS:
            yield Finding(
                parsed.path, line_of(call), CHECK_ID, Severity.ERROR, f"unconditional '{callee}()'; {SKIP_FIX}"
            )


def _calls_in_mark(parsed: ParsedFile, right: Node, bindings: dict[str, str]) -> Iterator[Finding]:
    for node in all_nodes(right):
        if node.type != "call":
            continue
        qualified = qualified_callee(callee_of(node), bindings) or callee_of(node)
        if qualified in PYTHON_SKIP_DECORATORS:
            yield Finding(
                parsed.path,
                line_of(node),
                CHECK_ID,
                Severity.ERROR,
                f"module-level pytestmark '{qualified}'; {SKIP_FIX}",
            )


def _pytestmark_skip_findings(parsed: ParsedFile, bindings: dict[str, str]) -> Iterator[Finding]:
    for assign in parsed.nodes_of("assignment"):
        right = assign.child_by_field_name("right")
        if right is not None and node_text(assign.child_by_field_name("left")) == "pytestmark":
            yield from _calls_in_mark(parsed, right, bindings)


def _python_skipped(parsed: ParsedFile) -> Iterator[Finding]:
    if not is_python_test_module(parsed):
        return
    bindings = import_bindings(parsed)
    for decorator in parsed.nodes_of("decorator"):
        name = _decorator_name(decorator, bindings)
        if name in PYTHON_SKIP_DECORATORS or _is_always_true_skipif(decorator, bindings):
            yield Finding(
                parsed.path, line_of(decorator), CHECK_ID, Severity.ERROR, f"unconditional '@{name}'; {SKIP_FIX}"
            )
    yield from _pytestmark_skip_findings(parsed, bindings)
    for function in parsed.nodes_of("function_definition"):
        if is_test_definition(function) or _has_fixture_decorator(function, bindings):
            yield from _function_skip_findings(parsed, function, bindings)


def _normalized_script_callee(call: Node, parsed: ParsedFile) -> str:
    resolution = script_tests(parsed).resolution
    qualified = resolution.qualified(call)
    raw = callee_of(call)
    return qualified.split(".", 1)[1] if qualified.startswith(("vitest.", "@jest/globals.")) else (qualified or raw)


def _is_conditional_script_skip(call: Node) -> bool:
    holder = call.parent
    while holder is not None:
        if holder.type in SCRIPT_BRANCH_KINDS:
            return True
        holder = holder.parent
    return False


def _script_skipped(parsed: ParsedFile) -> Iterator[Finding]:
    if not PurePath(parsed.path).name.endswith(SCRIPT_TEST_SUFFIXES):
        return
    for call, _, _ in calls_of(parsed, "call_expression"):
        name = _normalized_script_callee(call, parsed)
        if name in SCRIPT_ONLY_CALLEES:
            yield Finding(
                parsed.path, line_of(call), CHECK_ID, Severity.ERROR, f"focused test '{name}(...)'; {ONLY_FIX}"
            )
        elif name in SCRIPT_SKIP_CALLEES and not _is_conditional_script_skip(call):
            yield Finding(
                parsed.path, line_of(call), CHECK_ID, Severity.ERROR, f"skipped test '{name}(...)'; {SKIP_FIX}"
            )


def check_skipped_tests(parsed: ParsedFile) -> list[Finding]:
    if parsed.language == "python":
        return list(_python_skipped(parsed))
    if parsed.language in SCRIPT_LANGUAGES:
        return list(_script_skipped(parsed))
    return []


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Skipped and Focused Tests",
    summary=(
        "Unconditionally skipped tests (Python @pytest.mark.skip, @pytest.mark.skipif(True, ...), "
        "pytestmark skip, @unittest.skip, unconditional pytest.skip/self.skipTest; JS/TS/JSX/TSX "
        "test.skip, it.skip, describe.skip, *.skip.each, test.todo, it.todo, xit, xtest, xdescribe) and "
        "focused JS/TS tests (test.only, it.only, describe.only, fit, fdescribe)."
    ),
    run=requiring(mentions_any(REQUIRED_TEXT), check_skipped_tests),
)
