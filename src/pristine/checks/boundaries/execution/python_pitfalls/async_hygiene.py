from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.nodes import NESTED_SCOPE_KINDS
from pristine.syntax.parsing import ParsedFile, function_name, is_async, is_docstring, line_of, node_text, owned_nodes
from pristine.syntax.python_calls import qualified_callee
from pristine.syntax.python_scopes import ancestors

EXEMPT_DECORATORS = frozenset({"abstractmethod", "overload", "override"})
EXEMPT_ATTR_DECORATORS = frozenset({"exception_handler", "middleware", "defn", "run"})
ASYNC_DUNDERS = frozenset({"__aenter__", "__aexit__", "__aiter__", "__anext__"})
ENTRYPOINT_DIRS = frozenset({"cli", "scripts", "migrations", "alembic"})
MAIN_STRINGS = frozenset({'"__main__"', "'__main__'"})


def _is_exempt_decorator(decorator: Node) -> bool:
    expr = decorator.named_children[0] if decorator.named_children else None
    if expr is None:
        return False
    raw = callee_of(expr) if expr.type == "call" else (node_text(expr) or "")
    head, dot, tail = raw.rpartition(".")
    return tail in EXEMPT_DECORATORS or (bool(dot) and bool(head) and tail in EXEMPT_ATTR_DECORATORS)


def _has_exempt_decorator(function: Node) -> bool:
    parent = function.parent
    if parent is None or parent.type != "decorated_definition":
        return False
    return any(_is_exempt_decorator(child) for child in parent.named_children if child.type == "decorator")


def _base_tail(node: Node) -> str:
    target = node.child_by_field_name("value") if node.type == "subscript" else node
    return (node_text(target) or "").rsplit(".", 1)[-1]


def _in_exempt_class(function: Node) -> bool:
    definition = (
        function.parent if function.parent is not None and function.parent.type == "decorated_definition" else function
    )
    body = definition.parent
    owner = body.parent if body is not None and body.type == "block" else None
    if owner is None or owner.type != "class_definition":
        return False
    bases = owner.child_by_field_name("superclasses")
    return bases is not None and any(
        child.type != "keyword_argument" and _base_tail(child) != "object" for child in bases.named_children
    )


def _is_stub_statement(stmt: Node) -> bool:
    if stmt.type == "pass_statement":
        return True
    if stmt.type == "expression_statement" and stmt.named_child_count == 1:
        child = stmt.named_child(0)
        return child is not None and child.type == "ellipsis"
    if stmt.type != "raise_statement" or stmt.named_child_count != 1:
        return False
    raised = stmt.named_child(0)
    if raised is None:
        return False
    head = callee_of(raised) if raised.type == "call" else (node_text(raised) or "")
    return head.rsplit(".", 1)[-1] == "NotImplementedError"


def _is_stub_body(body: Node) -> bool:
    statements = [child for child in body.named_children if child.type != "comment" and not is_docstring(child)]
    return not statements or all(_is_stub_statement(stmt) for stmt in statements)


def _is_async_operation(node: Node) -> bool:
    return (
        node.type in {"await", "yield"}
        or is_async(node)
        or (node.type == "for_in_clause" and bool(node.children) and node.children[0].type == "async")
    )


def _has_async_operation(body: Node) -> bool:
    return any(_is_async_operation(node) for node in owned_nodes(body, NESTED_SCOPE_KINDS))


def _enclosing_function(node: Node) -> Node | None:
    return next((holder for holder in ancestors(node) if holder.type == "function_definition"), None)


def _is_main_guard(if_stmt: Node) -> bool:
    cond = if_stmt.child_by_field_name("condition")
    if cond is None or cond.type != "comparison_operator":
        return False
    parts = [node_text(child) or "" for child in cond.named_children]
    return "__name__" in parts and any(part in MAIN_STRINGS for part in parts)


def _is_entrypoint_module(parsed: ParsedFile) -> bool:
    if parsed.pure_path.name == "__main__.py" or parsed.text.startswith("#!"):
        return True
    return any(part.lower() in ENTRYPOINT_DIRS for part in parsed.pure_path.parts[:-1])


def _in_main_guard(node: Node) -> bool:
    return any(holder.type == "if_statement" and _is_main_guard(holder) for holder in ancestors(node))


def _cargo_cult_async_findings(parsed: ParsedFile, check_id: str) -> Iterator[Finding]:
    if parsed.is_test:
        return
    for fn in parsed.nodes_of("function_definition"):
        body = fn.child_by_field_name("body")
        if (
            body is None
            or not is_async(fn)
            or function_name(fn) in ASYNC_DUNDERS
            or _has_exempt_decorator(fn)
            or _in_exempt_class(fn)
            or _is_stub_body(body)
            or _has_async_operation(body)
        ):
            continue
        message = (
            f"async function '{function_name(fn)}' contains no await, async for, async with, or yield; "
            "define it as a regular function"
        )
        yield Finding(parsed.path, line_of(fn), check_id, Severity.WARNING, message)


def _asyncio_run_finding(parsed: ParsedFile, check_id: str, call: Node, *, entrypoint: bool) -> Finding | None:
    enclosing = _enclosing_function(call)
    if enclosing is not None and is_async(enclosing):
        msg = "calling 'asyncio.run()' inside an async function raises RuntimeError; await the coroutine directly"
        return Finding(parsed.path, line_of(call), check_id, Severity.ERROR, msg)
    if parsed.is_test or entrypoint or _in_main_guard(call):
        return None
    msg = (
        "'asyncio.run()' in a library module fails under an active event loop; "
        "keep event loop entrypoints in CLI or __main__ modules"
    )
    return Finding(parsed.path, line_of(call), check_id, Severity.WARNING, msg)


def _asyncio_call_findings(parsed: ParsedFile, check_id: str, bindings: dict[str, str]) -> Iterator[Finding]:
    if not any(target.partition(".")[0] == "asyncio" for target in bindings.values()):
        return
    entrypoint = _is_entrypoint_module(parsed)
    for call in parsed.nodes_of("call"):
        qualified = qualified_callee(callee_of(call), bindings)
        if qualified == "asyncio.run" and (
            finding := _asyncio_run_finding(parsed, check_id, call, entrypoint=entrypoint)
        ):
            yield finding
        elif qualified == "asyncio.get_event_loop" and not parsed.is_test:
            msg = "'asyncio.get_event_loop()' is deprecated without a running loop; use 'asyncio.get_running_loop()'"
            yield Finding(parsed.path, line_of(call), check_id, Severity.ERROR, msg)


def async_hygiene_findings(parsed: ParsedFile, check_id: str, bindings: dict[str, str]) -> Iterator[Finding]:
    yield from _cargo_cult_async_findings(parsed, check_id)
    yield from _asyncio_call_findings(parsed, check_id, bindings)
