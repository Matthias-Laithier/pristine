from collections.abc import Iterator
from pathlib import PurePath

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.checks.testing.script_scopes import SCRIPT_TEST_SUFFIXES, script_tests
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
SCRIPT_BASES = ("test", "it", "describe")
SCRIPT_SKIP_CALLEES = frozenset(
    {f"{b}{m}.skip{s}" for b in SCRIPT_BASES for m in ("", ".concurrent") for s in ("", ".each")}
    | {"test.todo", "it.todo", "xit", "xtest", "xdescribe"}
)
SCRIPT_SKIPIF_CALLEES = frozenset({f"{b}{m}.skipIf" for b in SCRIPT_BASES for m in ("", ".concurrent")})
SCRIPT_ONLY_CALLEES = frozenset(
    {f"{b}{m}.only{s}" for b in SCRIPT_BASES for m in ("", ".concurrent") for s in ("", ".each")} | {"fit", "fdescribe"}
)
SCRIPT_BRANCH_KINDS = frozenset({"if_statement", "ternary_expression", "switch_statement"})
REQUIRED_TEXT = {
    "python": ("skip",),
    **dict.fromkeys(SCRIPT_LANGUAGES, ("skip", "todo", "xit", "xtest", "xdescribe", "only", "fit", "fdescribe")),
}
SKIP_FIX = "fix the test or remove it instead of skipping it silently"
ONLY_FIX = "remove focus markers so the rest of the test suite is not skipped"


def _err(path: str, node: Node, message: str) -> Finding:
    return Finding(path, line_of(node), CHECK_ID, Severity.ERROR, message)


def _decorator_expr(decorator: Node) -> Node | None:
    return decorator.named_children[0] if decorator.named_children else None


def _decorator_name(decorator: Node, bindings: dict[str, str]) -> str:
    expr = _decorator_expr(decorator)
    if expr is None:
        return ""
    raw = callee_of(expr) if expr.type == "call" else (node_text(expr) or "")
    return qualified_callee(raw, bindings) or raw


def _skipif_condition_is_true(call: Node) -> bool:
    args = call.child_by_field_name("arguments")
    if args is None or not args.named_children:
        return False
    if args.named_children[0].type == "true":
        return True
    for arg in args.named_children:
        if arg.type == "keyword_argument" and node_text(arg.child_by_field_name("name")) == "condition":
            val = arg.child_by_field_name("value")
            return val is not None and val.type == "true"
    return False


def _is_always_true_skipif(decorator: Node, bindings: dict[str, str]) -> bool:
    expr = _decorator_expr(decorator)
    return (
        expr is not None
        and expr.type == "call"
        and _decorator_name(decorator, bindings) in PYTHON_SKIPIF_DECORATORS
        and _skipif_condition_is_true(expr)
    )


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
    for statement in () if body is None else body.named_children:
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
        if (qualified_callee(callee, bindings) or callee) in PYTHON_SKIP_CALLS or callee in PYTHON_SKIP_CALLS:
            yield _err(parsed.path, call, f"unconditional '{callee}()'; {SKIP_FIX}")


def _mark_skip_name(node: Node, bindings: dict[str, str]) -> str | None:
    if node.type == "call":
        raw = callee_of(node)
        q = qualified_callee(raw, bindings) or raw
        is_skip = q in PYTHON_SKIP_DECORATORS or (q in PYTHON_SKIPIF_DECORATORS and _skipif_condition_is_true(node))
        return q if is_skip else None
    p = node.parent
    nested = p is not None and (
        p.type == "attribute" or (p.type == "call" and p.child_by_field_name("function") == node)
    )
    if node.type not in {"attribute", "identifier"} or nested:
        return None
    raw = node_text(node) or ""
    q = qualified_callee(raw, bindings) or raw
    return q if q in PYTHON_SKIP_DECORATORS else None


def _pytestmark_skip_findings(parsed: ParsedFile, bindings: dict[str, str]) -> Iterator[Finding]:
    for assign in parsed.nodes_of("assignment"):
        right = assign.child_by_field_name("right")
        if right is None or node_text(assign.child_by_field_name("left")) != "pytestmark":
            continue
        yield from (
            _err(parsed.path, n, f"module-level pytestmark '{q}'; {SKIP_FIX}")
            for n in all_nodes(right)
            if (q := _mark_skip_name(n, bindings)) is not None
        )


def _python_skipped(parsed: ParsedFile) -> Iterator[Finding]:
    if not is_python_test_module(parsed):
        return
    bindings = import_bindings(parsed)
    for decorator in parsed.nodes_of("decorator"):
        name = _decorator_name(decorator, bindings)
        if name in PYTHON_SKIP_DECORATORS or _is_always_true_skipif(decorator, bindings):
            yield _err(parsed.path, decorator, f"unconditional '@{name}'; {SKIP_FIX}")
    yield from _pytestmark_skip_findings(parsed, bindings)
    for function in parsed.nodes_of("function_definition"):
        if is_test_definition(function) or _has_fixture_decorator(function, bindings):
            yield from _function_skip_findings(parsed, function, bindings)


def _normalized_script_callee(call: Node, parsed: ParsedFile) -> str:
    qualified = script_tests(parsed).resolution.qualified(call)
    return qualified.split(".", 1)[1] if qualified.startswith(("vitest.", "@jest/globals.")) else qualified


def _is_always_true_script_skipif(name: str, call: Node) -> bool:
    args = call.child_by_field_name("arguments") if name in SCRIPT_SKIPIF_CALLEES else None
    return args is not None and bool(args.named_children) and args.named_children[0].type == "true"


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
            yield _err(parsed.path, call, f"focused test '{name}(...)'; {ONLY_FIX}")
        elif (
            name in SCRIPT_SKIP_CALLEES or _is_always_true_script_skipif(name, call)
        ) and not _is_conditional_script_skip(call):
            yield _err(parsed.path, call, f"skipped test '{name}(...)'; {SKIP_FIX}")


def check_skipped_tests(parsed: ParsedFile) -> list[Finding]:
    if parsed.language == "python":
        return list(_python_skipped(parsed))
    return list(_script_skipped(parsed)) if parsed.language in SCRIPT_LANGUAGES else []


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
