from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.checks.testing.script_scopes import SCRIPT_TEST_SUFFIXES, ScriptResolution, script_tests
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, all_nodes, line_of, node_text
from pristine.syntax.python_calls import import_bindings, qualified_callee
from pristine.syntax.python_scopes import ancestors
from pristine.syntax.python_tests import is_python_test_module, is_test_definition

CHECK_ID = "TEST-6"
PYTHON_SKIP_DECORATORS = frozenset({"pytest.mark.skip", "unittest.skip"})
PYTHON_SKIPIF_DECORATORS = frozenset({"pytest.mark.skipif", "unittest.skipIf"})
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
SCRIPT_MEMBER_PROPS = frozenset({"skip", "skipIf", "only", "todo", "each"})
SCRIPT_BARE_CALLEES = frozenset({"xit", "xtest", "xdescribe", "fit", "fdescribe"})
SCRIPT_BRANCH_KINDS = frozenset({"if_statement", "ternary_expression", "switch_statement"})
MENTIONS_SKIP = mentions_any(
    {
        "python": ("skip",),
        **dict.fromkeys(SCRIPT_LANGUAGES, ("skip", "todo", "xit", "xtest", "xdescribe", "only", "fit", "fdescribe")),
    }
)
SKIP_FIX = "fix the test or remove it instead of skipping it silently"
ONLY_FIX = "remove focus markers so the rest of the test suite is not skipped"


def _err(path: str, node: Node, message: str) -> Finding:
    return Finding(path, line_of(node), CHECK_ID, Severity.ERROR, message)


def _is_fixture_decorator(decorator: Node, bindings: dict[str, str]) -> bool:
    if decorator.type != "decorator" or not decorator.named_child_count:
        return False
    expr = decorator.named_children[0]
    raw = callee_of(expr) if expr.type == "call" else (node_text(expr) or "")
    return (qualified_callee(raw, bindings) or raw) == "pytest.fixture"


def _skipif_condition_is_true(call: Node) -> bool:
    args = call.child_by_field_name("arguments")
    children = () if args is None else args.named_children
    return bool(children) and (
        children[0].type == "true"
        or any(
            arg.type == "keyword_argument"
            and node_text(arg.child_by_field_name("name")) == "condition"
            and (val := arg.child_by_field_name("value")) is not None
            and val.type == "true"
            for arg in children
        )
    )


def _has_fixture_decorator(function: Node, bindings: dict[str, str]) -> bool:
    parent = function.parent
    return (
        parent is not None
        and parent.type == "decorated_definition"
        and any(_is_fixture_decorator(child, bindings) for child in parent.named_children)
    )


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


def _decorator_skip_findings(parsed: ParsedFile, bindings: dict[str, str]) -> Iterator[Finding]:
    for decorator in parsed.nodes_of("decorator"):
        expr = decorator.named_children[0] if decorator.named_child_count else None
        if expr is not None and (name := _mark_skip_name(expr, bindings)) is not None:
            yield _err(parsed.path, decorator, f"unconditional '@{name}'; {SKIP_FIX}")


def _pytestmark_skip_findings(parsed: ParsedFile, bindings: dict[str, str]) -> Iterator[Finding]:
    for assign in parsed.nodes_of("assignment"):
        right = assign.child_by_field_name("right")
        if right is None or parsed.text_of(assign.child_by_field_name("left")) != "pytestmark":
            continue
        yield from (
            _err(parsed.path, n, f"module-level pytestmark '{q}'; {SKIP_FIX}")
            for n in all_nodes(right)
            if (q := _mark_skip_name(n, bindings)) is not None
        )


def _function_skip_findings(parsed: ParsedFile, function: Node, bindings: dict[str, str]) -> Iterator[Finding]:
    body = function.child_by_field_name("body")
    for stmt in () if body is None else body.named_children:
        target = stmt.named_children[0] if stmt.type == "expression_statement" and stmt.named_child_count else stmt
        if target.type != "call":
            continue
        callee = callee_of(target)
        if (qualified_callee(callee, bindings) or callee) in PYTHON_SKIP_CALLS or callee in PYTHON_SKIP_CALLS:
            yield _err(parsed.path, target, f"unconditional '{callee}()'; {SKIP_FIX}")


def _python_skipped(parsed: ParsedFile) -> Iterator[Finding]:
    if not is_python_test_module(parsed):
        return
    bindings = import_bindings(parsed)
    if "@" in parsed.text:
        yield from _decorator_skip_findings(parsed, bindings)
    if "pytestmark" in parsed.text:
        yield from _pytestmark_skip_findings(parsed, bindings)
    for function in parsed.nodes_of("function_definition"):
        if is_test_definition(function) or _has_fixture_decorator(function, bindings):
            yield from _function_skip_findings(parsed, function, bindings)


def _is_script_candidate(call: Node, parsed: ParsedFile, *, has_bare_import: bool) -> bool:
    fn = call.child_by_field_name("function")
    if fn is None:
        return False
    if fn.type != "member_expression":
        return fn.type == "identifier" and (has_bare_import or parsed.text_of(fn) in SCRIPT_BARE_CALLEES)
    prop = parsed.text_of(fn.child_by_field_name("property"))
    if prop not in SCRIPT_MEMBER_PROPS:
        return False
    if prop != "each":
        return True
    obj = fn.child_by_field_name("object")
    return (
        obj is not None
        and obj.type == "member_expression"
        and parsed.text_of(obj.child_by_field_name("property")) in {"skip", "only"}
    )


def _script_finding(path: str, call: Node, name: str) -> Finding | None:
    if name in SCRIPT_ONLY_CALLEES:
        return _err(path, call, f"focused test '{name}(...)'; {ONLY_FIX}")
    args = call.child_by_field_name("arguments") if name in SCRIPT_SKIPIF_CALLEES else None
    is_skip = name in SCRIPT_SKIP_CALLEES or (
        args is not None and bool(args.named_child_count) and args.named_children[0].type == "true"
    )
    if is_skip and not any(holder.type in SCRIPT_BRANCH_KINDS for holder in ancestors(call)):
        return _err(path, call, f"skipped test '{name}(...)'; {SKIP_FIX}")
    return None


def _script_skipped(parsed: ParsedFile) -> Iterator[Finding]:
    if not parsed.pure_path.name.endswith(SCRIPT_TEST_SUFFIXES):
        return
    has_bare_import = "import" in parsed.text and any(b in parsed.text for b in SCRIPT_BARE_CALLEES)
    resolution: ScriptResolution | None = None
    for call in parsed.nodes_of("call_expression"):
        if not _is_script_candidate(call, parsed, has_bare_import=has_bare_import):
            continue
        resolution = resolution or script_tests(parsed).resolution
        qualified = resolution.qualified(call)
        name = qualified.split(".", 1)[1] if qualified.startswith(("vitest.", "@jest/globals.")) else qualified
        if (finding := _script_finding(parsed.path, call, name)) is not None:
            yield finding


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
    run=requiring(lambda p: p.is_test and MENTIONS_SKIP(p), check_skipped_tests),
)
