from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, all_nodes, line_of, node_text
from pristine.syntax.python_calls import import_bindings, qualified_callee
from pristine.syntax.python_tests import is_python_test_module, is_test_definition

CHECK_ID, PYTHON_XFAIL = "TEST-6", "pytest.mark.xfail"
PAIR_ARITY = 2
PYTHON_SKIP_DECORATORS = frozenset({"pytest.mark.skip", "unittest.skip"})
PYTHON_SKIPIF_DECORATORS = frozenset({"pytest.mark.skipif", "unittest.skipIf"})
PYTHON_SKIP_CALLS = frozenset({"pytest.skip", "self.skipTest"})
SKIP_FIX = "fix the test or remove it instead of skipping it silently"
XFAIL_FIX = "pass strict=True so an unexpected pass fails instead of acting as a silent skip"


def _err(path: str, node: Node, message: str) -> Finding:
    return Finding(path, line_of(node), CHECK_ID, Severity.ERROR, message)


def _is_fixture(decorator: Node, bindings: dict[str, str]) -> bool:
    expr = decorator.named_children[0] if decorator.type == "decorator" and decorator.named_child_count else None
    raw = "" if expr is None else (callee_of(expr) if expr.type == "call" else (node_text(expr) or ""))
    return (qualified_callee(raw, bindings) or raw) == "pytest.fixture"


def _is_const_bool(node: Node | None, *, expected: bool) -> bool:
    if node is None:
        return False
    while node.type == "parenthesized_expression" and node.named_child_count == 1:
        node = node.named_child(0)
    if node.type == ("true" if expected else "false"):
        return True
    if node.type == "comparison_operator" and node.named_child_count == PAIR_ARITY:
        ops = [c.type for c in node.children if not c.is_named]
        same = (node_text(node.named_child(0)) or "") == (node_text(node.named_child(1)) or "")
        return (ops == ["=="] and same) if expected else (ops == ["!="] and same)
    return False


def _kw_bool(args: Node | None, name: str, *, expected: bool = True) -> bool:
    return args is not None and any(
        a.type == "keyword_argument"
        and node_text(a.child_by_field_name("name")) == name
        and _is_const_bool(a.child_by_field_name("value"), expected=expected)
        for a in args.named_children
    )


def _mark_skip_name(node: Node, bindings: dict[str, str]) -> str | None:
    if node.type == "call":
        q, args = qualified_callee(raw := callee_of(node), bindings) or raw, node.child_by_field_name("arguments")
        if q in PYTHON_SKIP_DECORATORS or (q == PYTHON_XFAIL and not _kw_bool(args, "strict")):
            return q
        first = args.named_children[0] if args is not None and args.named_child_count else None
        if q in PYTHON_SKIPIF_DECORATORS and (_is_const_bool(first, expected=True) or _kw_bool(args, "condition")):
            return q
        if q == "unittest.skipUnless" and (
            _is_const_bool(first, expected=False) or _kw_bool(args, "condition", expected=False)
        ):
            return q
        return None
    p = node.parent
    nested = p is not None and (
        p.type == "attribute" or (p.type == "call" and p.child_by_field_name("function") == node)
    )
    if node.type not in {"attribute", "identifier"} or nested:
        return None
    q = qualified_callee(raw := node_text(node) or "", bindings) or raw
    return q if q in PYTHON_SKIP_DECORATORS or q == PYTHON_XFAIL else None


def _skip_call_in_stmt(stmt: Node, bindings: dict[str, str]) -> tuple[Node, str] | None:
    target = stmt.named_children[0] if stmt.type == "expression_statement" and stmt.named_child_count else stmt
    if target.type == "call" and (
        (qualified_callee(callee := callee_of(target), bindings) or callee) in PYTHON_SKIP_CALLS
        or callee in PYTHON_SKIP_CALLS
    ):
        return target, callee
    return None


def _const_if_skips(stmt: Node, bindings: dict[str, str]) -> Iterator[tuple[Node, str]]:
    if stmt.type != "if_statement" or not _is_const_bool(stmt.child_by_field_name("condition"), expected=True):
        return
    conseq = stmt.child_by_field_name("consequence")
    for sub in () if conseq is None else conseq.named_children:
        if (hit := _skip_call_in_stmt(sub, bindings)) is not None:
            yield hit


def _function_skip_findings(parsed: ParsedFile, function: Node, bindings: dict[str, str]) -> Iterator[Finding]:
    body = function.child_by_field_name("body")
    for stmt in () if body is None else body.named_children:
        if (hit := _skip_call_in_stmt(stmt, bindings)) is not None:
            yield _err(parsed.path, hit[0], f"unconditional '{hit[1]}()'; {SKIP_FIX}")
            continue
        for target, callee in _const_if_skips(stmt, bindings):
            yield _err(parsed.path, target, f"unconditional '{callee}()'; {SKIP_FIX}")


def _mark_err(path: str, node: Node, name: str, *, mod: bool) -> Finding:
    if name == PYTHON_XFAIL:
        return _err(path, node, f"{'module-level ' if mod else ''}non-strict '{name}'; {XFAIL_FIX}")
    return _err(path, node, f"{f'module-level pytestmark {name!r}' if mod else f'unconditional @{name}'}; {SKIP_FIX}")


def python_skipped(parsed: ParsedFile) -> Iterator[Finding]:
    if not is_python_test_module(parsed):
        return
    bindings = import_bindings(parsed)
    for dec in parsed.nodes_of("decorator") if "@" in parsed.text else ():
        if dec.named_child_count and (name := _mark_skip_name(dec.named_children[0], bindings)) is not None:
            yield _mark_err(parsed.path, dec, name, mod=False)
    for assign in parsed.nodes_of("assignment") if "pytestmark" in parsed.text else ():
        right = assign.child_by_field_name("right")
        if right is None or parsed.text_of(assign.child_by_field_name("left")) != "pytestmark":
            continue
        yield from (
            _mark_err(parsed.path, n, q, mod=True)
            for n in all_nodes(right)
            if (q := _mark_skip_name(n, bindings)) is not None
        )
    for fn in parsed.nodes_of("function_definition"):
        p = fn.parent
        is_fix = (
            p is not None
            and p.type == "decorated_definition"
            and any(_is_fixture(c, bindings) for c in p.named_children)
        )
        if is_test_definition(fn) or is_fix:
            yield from _function_skip_findings(parsed, fn, bindings)
