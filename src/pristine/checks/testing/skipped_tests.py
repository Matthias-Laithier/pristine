from collections.abc import Iterator
from pathlib import PurePath

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.checks.testing.script_scopes import script_tests
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.calls import callee_of, calls_of
from pristine.syntax.parsing import ParsedFile, line_of, node_text
from pristine.syntax.python_calls import import_bindings, qualified_callee
from pristine.syntax.python_tests import is_python_test_module, is_test_definition

CHECK_ID = "TEST-6"
PYTHON_SKIP_DECORATORS = frozenset({"pytest.mark.skip", "unittest.skip"})
PYTHON_SKIP_CALLS = frozenset({"pytest.skip", "self.skipTest"})
SCRIPT_SKIP_CALLEES = frozenset(
    {"test.skip", "it.skip", "describe.skip", "test.todo", "it.todo", "xit", "xtest", "xdescribe"}
)
SCRIPT_TEST_SUFFIXES = (
    ".test.ts",
    ".spec.ts",
    ".test.tsx",
    ".spec.tsx",
    ".test.js",
    ".spec.js",
    ".test.jsx",
    ".spec.jsx",
    ".test.mts",
    ".spec.mts",
    ".test.cts",
    ".spec.cts",
)
REQUIRED_TEXT = {
    "python": ("skip",),
    **dict.fromkeys(SCRIPT_LANGUAGES, ("skip", "todo", "xit", "xtest", "xdescribe")),
}
SKIP_FIX = "fix the test or remove it instead of skipping it silently"


def _decorator_name(decorator: Node, bindings: dict[str, str]) -> str:
    expr = decorator.named_children[0] if decorator.named_children else None
    if expr is None:
        return ""
    raw = callee_of(expr) if expr.type == "call" else (node_text(expr) or "")
    return qualified_callee(raw, bindings) or raw


def _direct_body_calls(function: Node) -> Iterator[Node]:
    body = function.child_by_field_name("body")
    if body is None:
        return
    for statement in body.named_children:
        if statement.type == "call":
            yield statement
        elif (
            statement.type == "expression_statement"
            and statement.named_children
            and statement.named_children[0].type == "call"
        ):
            yield statement.named_children[0]


def _function_skip_findings(parsed: ParsedFile, function: Node, bindings: dict[str, str]) -> Iterator[Finding]:
    for call in _direct_body_calls(function):
        callee = callee_of(call)
        qualified = qualified_callee(callee, bindings) or callee
        if qualified in PYTHON_SKIP_CALLS or callee in PYTHON_SKIP_CALLS:
            yield Finding(
                parsed.path, line_of(call), CHECK_ID, Severity.ERROR, f"unconditional '{callee}()'; {SKIP_FIX}"
            )


def _python_skipped(parsed: ParsedFile) -> Iterator[Finding]:
    if not is_python_test_module(parsed):
        return
    bindings = import_bindings(parsed)
    for decorator in parsed.nodes_of("decorator"):
        name = _decorator_name(decorator, bindings)
        if name in PYTHON_SKIP_DECORATORS:
            yield Finding(
                parsed.path, line_of(decorator), CHECK_ID, Severity.ERROR, f"unconditional '@{name}'; {SKIP_FIX}"
            )
    for function in parsed.nodes_of("function_definition"):
        if is_test_definition(function):
            yield from _function_skip_findings(parsed, function, bindings)


def _normalized_script_callee(call: Node, parsed: ParsedFile) -> str:
    resolution = script_tests(parsed).resolution
    qualified = resolution.qualified(call)
    raw = callee_of(call)
    if qualified.startswith(("vitest.", "@jest/globals.")):
        return qualified.split(".", 1)[1]
    return qualified or raw


def _script_skipped(parsed: ParsedFile) -> Iterator[Finding]:
    if not PurePath(parsed.path).name.endswith(SCRIPT_TEST_SUFFIXES):
        return
    for call, _, _ in calls_of(parsed, "call_expression"):
        name = _normalized_script_callee(call, parsed)
        if name in SCRIPT_SKIP_CALLEES:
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
    title="Skipped Tests",
    summary=(
        "Unconditionally skipped tests: Python @pytest.mark.skip, @unittest.skip, and top-level pytest.skip / "
        "self.skipTest; JS/TS/JSX/TSX test.skip, it.skip, describe.skip, test.todo, it.todo, xit, xtest, xdescribe."
    ),
    run=requiring(mentions_any(REQUIRED_TEXT), check_skipped_tests),
)
