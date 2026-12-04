from collections.abc import Iterator
from pathlib import PurePath

lazy from tree_sitter import Node

from pristine.checks.boundaries.backend.loop_queries.scopes import (
    ScopeCache,
    ScopeVars,
    expr_refs_targets,
    is_var_ref,
    target_names,
)
from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import requiring
from pristine.files.path_roles import is_test_path
from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, is_async, line_of, node_text, subtree_nodes
from pristine.syntax.python_calls import import_bindings, qualified_callee
from pristine.syntax.python_scopes import ancestors

CHECK_ID = "SAFE-32"
LOOP_STOP = frozenset({"function_definition", "lambda", "class_definition", "for_statement", "while_statement"})
BATCH_CALLS = frozenset({"range", "batched", "chunked", "itertools.batched", "more_itertools.chunked"})
SA_EXEC_METHODS = frozenset({"execute", "scalar", "scalars"})
ASYNCPG_METHODS = frozenset({"fetch", "fetchrow", "fetchval"})
REDIS_METHODS = frozenset({"get", "hget", "hgetall", "exists", "smembers"})
DB_IMPORT_ROOTS = frozenset({"asyncpg", "psycopg", "psycopg2", "databases", "aiosqlite"})
QUERY_TOKENS = ("select", "execute", "scalar", "fetch", "Session", "Redis", "redis", "aioredis")


def _might_have_loop_queries(parsed: ParsedFile) -> bool:
    return parsed.language == "python" and "for" in parsed.text and any(tok in parsed.text for tok in QUERY_TOKENS)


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


def _loop_owned_nodes(body: Node) -> Iterator[Node]:
    pending = list(reversed(body.named_children))
    while pending:
        node = pending.pop()
        if node.type in LOOP_STOP or (node.type == "with_statement" and _is_pipeline_with(node)):
            continue
        yield node
        pending.extend(reversed(node.named_children))


def _contains_select(node: Node) -> bool:
    return any(n.type == "call" and callee_of(n).rsplit(".", 1)[-1] == "select" for n in subtree_nodes(node))


def _is_sa_select_exec(args: Node, select_vars: dict[str, bool], *, refs_args: bool) -> bool:
    if _contains_select(args) and refs_args:
        return True
    stmt_hits = [node_text(n) or "" for n in subtree_nodes(args) if is_var_ref(n) and node_text(n) in select_vars]
    return bool(stmt_hits) and (refs_args or any(select_vars[name] for name in stmt_hits))


def _query_kind(
    call: Node, vars_in_scope: ScopeVars, select_vars: dict[str, bool], targets: frozenset[str], *, has_db: bool
) -> str | None:
    callee, args = callee_of(call), call.child_by_field_name("arguments")
    if "." not in callee or args is None or not args.named_children:
        return None
    sessions, redises, dbs = vars_in_scope
    receiver, method = callee.rsplit(".", 1)
    refs_args = expr_refs_targets(args, targets)
    if method in SA_EXEC_METHODS and _is_sa_select_exec(args, select_vars, refs_args=refs_args):
        return "SQLAlchemy read query"
    if method == "get" and receiver in sessions and refs_args:
        return "SQLAlchemy session.get() query"
    if method in ASYNCPG_METHODS and (has_db or receiver in dbs) and refs_args:
        return "database fetch query"
    return "Redis single-key read" if method in REDIS_METHODS and receiver in redises and refs_args else None


def _update_select_vars(node: Node, select_vars: dict[str, bool], targets: frozenset[str]) -> None:
    left, right = node.child_by_field_name("left"), node.child_by_field_name("right")
    name = node_text(left) if left is not None and left.type == "identifier" else None
    if name is None:
        return
    if right is not None and _contains_select(right):
        select_vars[name] = expr_refs_targets(right, targets)
    else:
        select_vars.pop(name, None)


def _loop_findings(
    parsed: ParsedFile, loop: Node, bindings: dict[str, str], vars_in_scope: ScopeVars, *, has_db: bool
) -> Iterator[Finding]:
    body, left = loop.child_by_field_name("body"), loop.child_by_field_name("left")
    if body is None or left is None or is_async(loop) or _is_exempt_iterable(loop, bindings):
        return
    if any(a.type == "with_statement" and _is_pipeline_with(a) for a in ancestors(loop)):
        return
    targets = frozenset(target_names(left))
    if not targets:
        return
    select_vars: dict[str, bool] = {}
    for node in _loop_owned_nodes(body):
        if node.type == "assignment":
            _update_select_vars(node, select_vars, targets)
        elif node.type == "call" and (
            (kind := _query_kind(node, vars_in_scope, select_vars, targets, has_db=has_db)) is not None
        ):
            msg = f"{kind} '{callee_of(node)}()' runs inside a for loop over loop item (N+1 query); batch the read"
            yield Finding(parsed.path, line_of(node), CHECK_ID, Severity.ERROR, msg)


def check_loop_queries(parsed: ParsedFile) -> list[Finding]:
    if parsed.language != "python" or is_test_path(PurePath(parsed.path)):
        return []
    bindings = import_bindings(parsed)
    has_db = any(target.partition(".")[0] in DB_IMPORT_ROOTS for target in bindings.values())
    scopes = ScopeCache(parsed.root, bindings)
    findings = [
        f
        for loop in parsed.nodes_of("for_statement")
        for f in _loop_findings(parsed, loop, bindings, scopes.for_loop(loop), has_db=has_db)
    ]
    return sorted(findings, key=lambda finding: finding.line)


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Loop N+1 Database and Redis Queries",
    summary=(
        "Database and Redis read queries inside synchronous Python for loops referencing loop targets: "
        "SQLAlchemy execute/scalar/scalars(select(...)) and Session.get(), asyncpg/psycopg fetch/fetchrow/fetchval, "
        "and Redis get/hget/hgetall/exists/smembers outside pipeline() blocks. Tests are exempt."
    ),
    run=requiring(_might_have_loop_queries, check_loop_queries),
)
