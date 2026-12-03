from collections.abc import Iterator
from pathlib import PurePath

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.files.path_roles import is_test_path
from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, is_async, line_of, node_text, owned_nodes, subtree_nodes
from pristine.syntax.python_calls import import_bindings, qualified_callee
from pristine.syntax.python_scopes import ancestors

CHECK_ID = "SAFE-32"
LOOP_STOP = frozenset({"function_definition", "lambda", "class_definition", "for_statement", "while_statement"})
SCOPE_BREAK = frozenset({"function_definition", "lambda", "class_definition"})
BATCH_CALLS = frozenset({"range", "batched", "chunked", "itertools.batched", "more_itertools.chunked"})
SA_EXEC_METHODS = frozenset({"execute", "scalar", "scalars"})
ASYNCPG_METHODS = frozenset({"fetch", "fetchrow", "fetchval"})
REDIS_METHODS = frozenset({"get", "hget", "hgetall", "exists", "smembers"})
SESSION_TYPES = frozenset({"AsyncSession", "Session"})
REDIS_TYPES = frozenset({"Redis", "AsyncRedis"})
REQUIRED_TEXT = {"python": ("for ",)}


def _is_attr_name(node: Node) -> bool:
    parent = node.parent
    return parent is not None and parent.type == "attribute" and node == parent.child_by_field_name("attribute")


def _is_var_ref(node: Node) -> bool:
    parent = node.parent
    is_kw = parent is not None and parent.type == "keyword_argument" and node == parent.child_by_field_name("name")
    return node.type == "identifier" and not _is_attr_name(node) and not is_kw


def _type_names(node: Node | None) -> set[str]:
    nodes = () if node is None else subtree_nodes(node)
    return {
        t
        for c in nodes
        if c.type == "identifier"
        and (c.parent is None or c.parent.type != "attribute" or _is_attr_name(c))
        and (t := node_text(c)) is not None
    }


def _is_redis_factory(node: Node | None, bindings: dict[str, str]) -> bool:
    expr = node.named_children[0] if node is not None and node.type == "await" and node.named_children else node
    if expr is None or expr.type != "call":
        return False
    raw = callee_of(expr)
    q = qualified_callee(raw, bindings) or raw
    tail = raw.rsplit(".", 1)[-1]
    return (
        q.split(".")[0] in {"redis", "aioredis"}
        or tail in REDIS_TYPES
        or (tail == "from_url" and (raw == "from_url" or "redis" in q.lower()))
    )


def _param_name(param: Node) -> str | None:
    name_node = param.child_by_field_name("name")
    if name_node is None and param.type == "typed_parameter":
        name_node = next((c for c in param.named_children if c.type == "identifier"), None)
    return node_text(name_node)


def _record_binding(node: Node, bindings: dict[str, str], sessions: set[str], redises: set[str]) -> None:
    if node.type == "assignment":
        left = node.child_by_field_name("left")
        name = node_text(left) if left is not None and left.type == "identifier" else None
        if name is None:
            return
        types = _type_names(node.child_by_field_name("type"))
        if types & SESSION_TYPES:
            sessions.add(name)
        if types & REDIS_TYPES or _is_redis_factory(node.child_by_field_name("right"), bindings):
            redises.add(name)
    elif node.type == "with_item":
        val = node.child_by_field_name("value")
        expr = val.named_children[0] if val is not None and val.type == "as_pattern" and val.named_children else None
        alias = node_text(val.child_by_field_name("alias")) if val is not None and expr is not None else None
        if alias is not None and _is_redis_factory(expr, bindings):
            redises.add(alias)


def _collect_scope(scope: Node, bindings: dict[str, str], sessions: set[str], redises: set[str]) -> None:
    params = scope.child_by_field_name("parameters")
    for param in [] if params is None else params.named_children:
        name, types = _param_name(param), _type_names(param.child_by_field_name("type"))
        if name is not None and types & SESSION_TYPES:
            sessions.add(name)
        if name is not None and types & REDIS_TYPES:
            redises.add(name)
    body = scope.child_by_field_name("body") if scope.type == "function_definition" else scope
    for node in [] if body is None else owned_nodes(body, SCOPE_BREAK):
        _record_binding(node, bindings, sessions, redises)


def _is_pipeline_with(with_node: Node) -> bool:
    clause = next((c for c in with_node.named_children if c.type == "with_clause"), None)
    return clause is not None and any(
        n.type == "call" and callee_of(n).rsplit(".", 1)[-1] == "pipeline" for n in subtree_nodes(clause)
    )


def _is_exempt_iterable(loop: Node, bindings: dict[str, str]) -> bool:
    iterable = loop.child_by_field_name("right")
    if iterable is None:
        return True
    if iterable.type == "subscript":
        return any(c.type == "slice" for c in iterable.named_children)
    if iterable.type != "call":
        return False
    raw = callee_of(iterable)
    return raw in BATCH_CALLS or (qualified_callee(raw, bindings) or "") in BATCH_CALLS


def _loop_owned_calls(body: Node) -> Iterator[Node]:
    pending = list(reversed(body.named_children))
    while pending:
        node = pending.pop()
        if node.type in LOOP_STOP or (node.type == "with_statement" and _is_pipeline_with(node)):
            continue
        if node.type == "call":
            yield node
        pending.extend(reversed(node.named_children))


def _query_kind(call: Node, sessions: set[str], redises: set[str]) -> str | None:
    callee, args = callee_of(call), call.child_by_field_name("arguments")
    if "." not in callee or args is None:
        return None
    receiver, method = callee.rsplit(".", 1)
    if method in SA_EXEC_METHODS and any(
        n.type == "call" and callee_of(n).rsplit(".", 1)[-1] == "select" for n in subtree_nodes(args)
    ):
        return "SQLAlchemy read query"
    if method == "get" and receiver in sessions:
        return "SQLAlchemy session.get() query"
    if method in ASYNCPG_METHODS:
        return "database fetch query"
    if method in REDIS_METHODS and receiver in redises:
        return "Redis single-key read"
    return None


def _args_ref(call: Node, targets: set[str]) -> bool:
    args = call.child_by_field_name("arguments")
    return (
        args is not None
        and bool(args.named_children)
        and any(_is_var_ref(n) and node_text(n) in targets for n in subtree_nodes(args))
    )


def _loop_findings(parsed: ParsedFile, loop: Node, bindings: dict[str, str]) -> Iterator[Finding]:
    body, left = loop.child_by_field_name("body"), loop.child_by_field_name("left")
    if body is None or left is None or is_async(loop) or _is_exempt_iterable(loop, bindings):
        return
    if any(a.type == "with_statement" and _is_pipeline_with(a) for a in ancestors(loop)):
        return
    targets = {
        n
        for nd in subtree_nodes(left)
        if nd.type == "identifier" and not _is_attr_name(nd) and (n := node_text(nd)) is not None and n != "_"
    }
    if not targets:
        return
    sessions, redises = set[str](), set[str]()
    for scope in [parsed.root, *(a for a in ancestors(loop) if a.type == "function_definition")]:
        _collect_scope(scope, bindings, sessions, redises)
    for call in _loop_owned_calls(body):
        kind = _query_kind(call, sessions, redises)
        if kind is not None and _args_ref(call, targets):
            msg = f"{kind} '{callee_of(call)}()' runs inside a for loop over loop item (N+1 query); batch the read"
            yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.ERROR, msg)


def check_loop_queries(parsed: ParsedFile) -> list[Finding]:
    if parsed.language != "python" or is_test_path(PurePath(parsed.path)):
        return []
    bindings = import_bindings(parsed)
    findings = [f for loop in parsed.nodes_of("for_statement") for f in _loop_findings(parsed, loop, bindings)]
    return sorted(findings, key=lambda finding: finding.line)


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Loop N+1 Database and Redis Queries",
    summary=(
        "Database and Redis read queries inside synchronous Python for loops referencing loop targets: "
        "SQLAlchemy execute/scalar/scalars(select(...)) and Session.get(), asyncpg/psycopg fetch/fetchrow/fetchval, "
        "and Redis get/hget/hgetall/exists/smembers outside pipeline() blocks. Tests are exempt."
    ),
    run=requiring(mentions_any(REQUIRED_TEXT), check_loop_queries),
)
