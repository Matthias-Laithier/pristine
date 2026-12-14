from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of, has_unknown_argument
from pristine.syntax.parsing import ParsedFile, line_of, node_text, owned_nodes
from pristine.syntax.python_calls import keyword_values, positional_arguments, qualified_callee
from pristine.syntax.python_scopes import ancestors

MIN_ADD_COLUMN_ARGS = 2
ASYNCIO_SYNC_PRIMITIVES = frozenset(
    {
        "asyncio.Lock",
        "asyncio.Semaphore",
        "asyncio.BoundedSemaphore",
        "asyncio.Event",
        "asyncio.Condition",
    }
)
FINALLY_SCOPE_BREAK = frozenset(
    {"function_definition", "class_definition", "lambda", "for_statement", "while_statement"}
)
FINALLY_RETURN_BREAK = frozenset({"function_definition", "class_definition", "lambda"})
SUBPROCESS_CHECK_MSG = (
    "discarded subprocess.run() without check=True silently ignores non-zero exit codes; "
    "pass check=True or inspect result.returncode"
)
POPEN_WAIT_MSG = "Popen.wait() with stdout=PIPE or stderr=PIPE can deadlock when buffers fill; use communicate()"
FINALLY_CTRL_MSG = "'{}' inside a finally block silently swallows active exceptions; move control flow outside finally"
ASYNCIO_GLOBAL_MSG = "module/class-level '{}()' is created outside an active event loop; construct it inside an async function or lifespan"
ALEMBIC_NULLABLE_MSG = (
    "op.add_column(..., nullable=False) without server_default= fails on non-empty tables; "
    "add server_default= or migrate in two steps"
)


def _call_args(call: Node) -> list[Node]:
    args = call.child_by_field_name("arguments")
    return [] if args is None else [c for c in args.named_children if c.type != "comment"]


def _is_discarded_run(call: Node) -> bool:
    parent = call.parent
    return parent is not None and parent.type in {"expression_statement", "block", "module"}


def _owner_fn_id(node: Node) -> int:
    return next((a.id for a in ancestors(node) if a.type == "function_definition"), 0)


def _popen_pipe_target(call: Node, args: list[Node]) -> tuple[int, str, tuple[str, ...]] | None:
    kws = keyword_values(args)
    streams = tuple(
        k
        for k in ("stdout", "stderr")
        if (v := kws.get(k)) is not None and (node_text(v) or "").rsplit(".", 1)[-1] == "PIPE"
    )
    parent = call.parent
    if not streams or parent is None or parent.type != "assignment":
        return None
    target = node_text(parent.child_by_field_name("left")) or ""
    return (_owner_fn_id(call), target, streams) if target else None


def _owner_node_for_id(parsed: ParsedFile, owner_id: int) -> Node:
    if owner_id == 0:
        return parsed.root
    return next((fn for fn in parsed.nodes_of("function_definition") if fn.id == owner_id), parsed.root)


def _streams_drained(parsed: ParsedFile, owner_id: int, var: str, streams: tuple[str, ...]) -> bool:
    text = parsed.text_of(_owner_node_for_id(parsed, owner_id)) or ""
    return all(f"{var}.{stream}" in text for stream in streams)


def _subprocess_findings(parsed: ParsedFile, check_id: str, bindings: dict[str, str]) -> Iterator[Finding]:
    if "subprocess" not in parsed.text and "Popen" not in parsed.text:
        return
    pipe_vars: dict[tuple[int, str], tuple[str, ...]] = {}
    for call in parsed.nodes_of("call"):
        q = qualified_callee(callee_of(call), bindings) or callee_of(call)
        args = _call_args(call)
        if (
            q == "subprocess.run"
            and _is_discarded_run(call)
            and not has_unknown_argument(args)
            and "check" not in keyword_values(args)
        ):
            yield Finding(parsed.path, line_of(call), check_id, Severity.WARNING, SUBPROCESS_CHECK_MSG)
        elif q == "subprocess.Popen" and (entry := _popen_pipe_target(call, args)) is not None:
            pipe_vars[entry[0], entry[1]] = entry[2]
    if not pipe_vars:
        return
    for call in parsed.nodes_of("call"):
        callee = callee_of(call)
        if not callee.endswith(".wait"):
            continue
        key = (_owner_fn_id(call), callee.removesuffix(".wait"))
        if (streams := pipe_vars.get(key)) is not None and not _streams_drained(parsed, key[0], key[1], streams):
            yield Finding(parsed.path, line_of(call), check_id, Severity.ERROR, POPEN_WAIT_MSG)


def _clause_escape_findings(parsed: ParsedFile, clause: Node, check_id: str) -> Iterator[Finding]:
    for node in owned_nodes(clause, FINALLY_RETURN_BREAK):
        if node.type == "return_statement":
            yield Finding(parsed.path, line_of(node), check_id, Severity.ERROR, FINALLY_CTRL_MSG.format("return"))
    for node in owned_nodes(clause, FINALLY_SCOPE_BREAK):
        if node.type in {"break_statement", "continue_statement"}:
            kw = node.type.removesuffix("_statement")
            yield Finding(parsed.path, line_of(node), check_id, Severity.ERROR, FINALLY_CTRL_MSG.format(kw))


def _finally_findings(parsed: ParsedFile, check_id: str) -> Iterator[Finding]:
    if "finally" not in parsed.text:
        return
    for clause in parsed.nodes_of("finally_clause"):
        yield from _clause_escape_findings(parsed, clause, check_id)


def _inside_function_or_lambda(node: Node) -> bool:
    return any(a.type in {"function_definition", "lambda"} for a in ancestors(node))


def _module_level_asyncio_findings(parsed: ParsedFile, check_id: str, bindings: dict[str, str]) -> Iterator[Finding]:
    if "asyncio" not in parsed.text and not any(v.startswith("asyncio.") for v in bindings.values()):
        return
    for call in parsed.nodes_of("call"):
        q = qualified_callee(callee_of(call), bindings)
        if q in ASYNCIO_SYNC_PRIMITIVES and not _inside_function_or_lambda(call):
            yield Finding(parsed.path, line_of(call), check_id, Severity.ERROR, ASYNCIO_GLOBAL_MSG.format(q))


def _alembic_add_column_findings(parsed: ParsedFile, check_id: str) -> Iterator[Finding]:
    if "add_column" not in parsed.text or "nullable" not in parsed.text:
        return
    for call in parsed.nodes_of("call"):
        if callee_of(call) != "op.add_column":
            continue
        pos = positional_arguments(_call_args(call))
        col = pos[1] if len(pos) >= MIN_ADD_COLUMN_ARGS else keyword_values(_call_args(call)).get("column")
        if col is None or col.type != "call" or callee_of(col).rsplit(".", 1)[-1] != "Column":
            continue
        kws = keyword_values(_call_args(col))
        nullable = kws.get("nullable")
        if nullable is not None and nullable.type == "false" and "server_default" not in kws:
            yield Finding(parsed.path, line_of(call), check_id, Severity.WARNING, ALEMBIC_NULLABLE_MSG)


def runtime_footgun_findings(parsed: ParsedFile, check_id: str, bindings: dict[str, str]) -> Iterator[Finding]:
    if parsed.is_test:
        return
    yield from _subprocess_findings(parsed, check_id, bindings)
    yield from _finally_findings(parsed, check_id)
    yield from _module_level_asyncio_findings(parsed, check_id, bindings)
    yield from _alembic_add_column_findings(parsed, check_id)
