from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.checks.testing import script_scopes as sc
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
SCRIPT_BASES, SCRIPT_BASE_SET = ("test", "it", "describe"), frozenset({"test", "it", "describe"})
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


def _skipif_true(call: Node) -> bool:
    args = call.child_by_field_name("arguments")
    children = () if args is None else args.named_children
    return bool(children) and (
        children[0].type == "true"
        or any(
            a.type == "keyword_argument"
            and node_text(a.child_by_field_name("name")) == "condition"
            and (v := a.child_by_field_name("value")) is not None
            and v.type == "true"
            for a in children
        )
    )


def _mark_skip_name(node: Node, bindings: dict[str, str]) -> str | None:
    if node.type == "call":
        q = qualified_callee(raw := callee_of(node), bindings) or raw
        is_skip = q in PYTHON_SKIP_DECORATORS or (q in PYTHON_SKIPIF_DECORATORS and _skipif_true(node))
        return q if is_skip else None
    p = node.parent
    nested = p is not None and (
        p.type == "attribute" or (p.type == "call" and p.child_by_field_name("function") == node)
    )
    if node.type not in {"attribute", "identifier"} or nested:
        return None
    q = qualified_callee(raw := node_text(node) or "", bindings) or raw
    return q if q in PYTHON_SKIP_DECORATORS else None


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
    for dec in parsed.nodes_of("decorator") if "@" in parsed.text else ():
        expr = dec.named_children[0] if dec.named_child_count else None
        if expr is not None and (name := _mark_skip_name(expr, bindings)) is not None:
            yield _err(parsed.path, dec, f"unconditional '@{name}'; {SKIP_FIX}")
    for assign in parsed.nodes_of("assignment") if "pytestmark" in parsed.text else ():
        right = assign.child_by_field_name("right")
        if right is None or parsed.text_of(assign.child_by_field_name("left")) != "pytestmark":
            continue
        yield from (
            _err(parsed.path, n, f"module-level pytestmark '{q}'; {SKIP_FIX}")
            for n in all_nodes(right)
            if (q := _mark_skip_name(n, bindings)) is not None
        )
    for fn in parsed.nodes_of("function_definition"):
        p = fn.parent
        is_fix = (
            p is not None
            and p.type == "decorated_definition"
            and any(_is_fixture_decorator(c, bindings) for c in p.named_children)
        )
        if is_test_definition(fn) or is_fix:
            yield from _function_skip_findings(parsed, fn, bindings)


def _framework_imports(parsed: ParsedFile) -> tuple[frozenset[str], frozenset[str]]:
    if "vitest" not in parsed.text and "@jest/globals" not in parsed.text:
        return SCRIPT_BARE_CALLEES, SCRIPT_BASE_SET
    bare, roots = set(SCRIPT_BARE_CALLEES), set(SCRIPT_BASE_SET)
    for stmt in parsed.nodes_by_type.get("import_statement", ()):
        if (parsed.text_of(stmt.child_by_field_name("source")) or "").strip("'\"`") not in sc.FRAMEWORKS:
            continue
        for local, target in sc.imported_names(stmt).items():
            name = target.split(".", 1)[1] if "." in target else target
            bare.add(local) if name in SCRIPT_BARE_CALLEES else None
            roots.add(local) if (target in sc.FRAMEWORKS or name in SCRIPT_BASE_SET) else None
    return frozenset(bare), frozenset(roots)


def _is_script_candidate(fn: Node, parsed: ParsedFile, bare_names: frozenset[str], root_names: frozenset[str]) -> bool:
    if fn.type != "member_expression":
        return fn.type == "identifier" and (parsed.text_of(fn) or "") in bare_names
    prop = parsed.text_of(fn.child_by_field_name("property"))
    obj = fn.child_by_field_name("object")
    if prop not in SCRIPT_MEMBER_PROPS:
        return False
    if prop == "each" and (obj is None or parsed.text_of(obj.child_by_field_name("property")) not in {"skip", "only"}):
        return False
    while obj is not None and obj.type == "member_expression":
        obj = obj.child_by_field_name("object")
    return obj is not None and obj.type == "identifier" and (parsed.text_of(obj) or "") in root_names


def _script_finding(path: str, call: Node, name: str) -> Finding | None:
    if name in SCRIPT_ONLY_CALLEES:
        return _err(path, call, f"focused test '{name}(...)'; {ONLY_FIX}")
    args = call.child_by_field_name("arguments") if name in SCRIPT_SKIPIF_CALLEES else None
    is_skip = name in SCRIPT_SKIP_CALLEES or (
        args is not None and bool(args.named_child_count) and args.named_children[0].type == "true"
    )
    if not is_skip or any(h.type in SCRIPT_BRANCH_KINDS for h in ancestors(call)):
        return None
    return _err(path, call, f"skipped test '{name}(...)'; {SKIP_FIX}")


def _script_skipped(parsed: ParsedFile) -> Iterator[Finding]:
    if not parsed.pure_path.name.endswith(sc.SCRIPT_TEST_SUFFIXES):
        return
    bare_names, root_names = _framework_imports(parsed)
    resolution: sc.ScriptResolution | None = None
    for call in parsed.nodes_of("call_expression"):
        fn = call.child_by_field_name("function")
        if fn is None or not _is_script_candidate(fn, parsed, bare_names, root_names):
            continue
        if resolution is None:
            cached = parsed.derived.get(sc.resolved_tests)
            resolution = cached.resolution if isinstance(cached, sc.ScriptTests) else sc.ScriptResolution()
        q = resolution.qualified(call)
        name = q.split(".", 1)[1] if q.startswith(("vitest.", "@jest/globals.")) else q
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
