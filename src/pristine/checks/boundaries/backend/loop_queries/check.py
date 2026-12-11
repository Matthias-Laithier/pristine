from collections.abc import Iterator
from typing import NamedTuple

lazy from tree_sitter import Node

from pristine.checks.boundaries.backend.loop_queries.scopes import (
    ScopeCache,
    expr_refs_targets,
    is_var_ref,
    target_names,
)
from pristine.checks.boundaries.backend.loop_queries.scripts import script_loop_findings
from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, compact_text, is_async, line_of, subtree_nodes
from pristine.syntax.python_calls import import_bindings, qualified_callee
from pristine.syntax.python_scopes import ancestors

CHECK_ID = "SAFE-32"
LOOP_STOP = frozenset({"function_definition", "lambda", "class_definition", "for_statement", "while_statement"})
BATCH_CALLS = frozenset({"range", "batched", "chunked", "itertools.batched", "more_itertools.chunked"})
SA_EXEC_METHODS = frozenset({"execute", "scalar", "scalars"})
ASYNCPG_METHODS = frozenset({"fetch", "fetchrow", "fetchval"})
REDIS_METHODS = frozenset({"get", "hget", "hgetall", "exists", "smembers"})
DB_IMPORT_ROOTS = frozenset({"asyncpg", "psycopg", "psycopg2", "databases", "aiosqlite"})
DB_TEXT_TOKENS = ("asyncpg", "psycopg", "databases", "aiosqlite", "Connection", "Pool", "Database", "Cursor")
REDIS_TEXT_TOKENS = ("Redis", "redis", "from_url")
REDIS_METHOD_TOKENS = ("get", "exists", "smembers")


class _ScanCtx(NamedTuple):
    parsed: ParsedFile
    bindings: dict[str, str]
    scopes: ScopeCache
    active: frozenset[str]
    can_sa: bool
    has_db: bool
    has_pipe: bool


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


def _loop_owned_nodes(body: Node, *, check_pipeline: bool) -> Iterator[Node]:
    pending = list(reversed(body.named_children)) if body.named_child_count else []
    while pending:
        node = pending.pop()
        kind = node.type
        if kind in LOOP_STOP or (check_pipeline and kind == "with_statement" and _is_pipeline_with(node)):
            continue
        if kind in {"assignment", "call"}:
            yield node
        if node.named_child_count:
            pending.extend(reversed(node.named_children))


def _contains_select(parsed: ParsedFile, node: Node) -> bool:
    return "select" in (parsed.text_of(node) or "") and any(
        n.type == "call" and callee_of(n).rsplit(".", 1)[-1] == "select" for n in subtree_nodes(node)
    )


def _is_sa_select_exec(parsed: ParsedFile, args: Node, select_vars: dict[str, bool], *, refs_args: bool) -> bool:
    if refs_args and _contains_select(parsed, args):
        return True
    if not select_vars:
        return False
    t = parsed.text_of
    stmt_hits = [name for n in subtree_nodes(args) if is_var_ref(n) and (name := t(n)) in select_vars]
    return bool(stmt_hits) and (refs_args or any(select_vars[name] for name in stmt_hits))


def _update_select_vars(parsed: ParsedFile, node: Node, select_vars: dict[str, bool], targets: frozenset[str]) -> None:
    left, right = node.child_by_field_name("left"), node.child_by_field_name("right")
    if left is None or left.type != "identifier" or (name := parsed.text_of(left)) is None:
        return
    if right is not None and _contains_select(parsed, right):
        select_vars[name] = expr_refs_targets(parsed, right, targets)
    else:
        select_vars.pop(name, None)


def _query_kind(
    ctx: _ScanCtx, loop: Node, parts: tuple[str, str, Node], select_vars: dict[str, bool], targets: frozenset[str]
) -> str | None:
    receiver, method, args = parts
    refs = expr_refs_targets(ctx.parsed, args, targets)
    if method in SA_EXEC_METHODS:
        return "SQLAlchemy read query" if _is_sa_select_exec(ctx.parsed, args, select_vars, refs_args=refs) else None
    if not refs:
        return None
    if method in ASYNCPG_METHODS and ctx.has_db:
        return "database fetch query"
    sessions, redises, dbs = ctx.scopes.for_loop(loop)
    if method == "get" and receiver in sessions:
        return "SQLAlchemy session.get() query"
    if method in ASYNCPG_METHODS and receiver in dbs:
        return "database fetch query"
    return "Redis single-key read" if method in REDIS_METHODS and receiver in redises else None


def _call_finding(
    ctx: _ScanCtx, loop: Node, call: Node, select_vars: dict[str, bool], targets: frozenset[str]
) -> Finding | None:
    func = call.child_by_field_name("function")
    if func is None or func.type != "attribute":
        return None
    if (method := ctx.parsed.text_of(func.child_by_field_name("attribute")) or "") not in ctx.active:
        return None
    args = call.child_by_field_name("arguments")
    if args is None or not args.named_child_count:
        return None
    receiver = compact_text(func.child_by_field_name("object"))
    if (kind := _query_kind(ctx, loop, (receiver, method, args), select_vars, targets)) is None:
        return None
    msg = f"{kind} '{receiver}.{method}()' runs inside a for loop over loop item (N+1 query); batch the read"
    return Finding(ctx.parsed.path, line_of(call), CHECK_ID, Severity.ERROR, msg)


def _loop_findings(ctx: _ScanCtx, loop: Node) -> Iterator[Finding]:
    body, left = loop.child_by_field_name("body"), loop.child_by_field_name("left")
    if body is None or left is None or is_async(loop) or _is_exempt_iterable(loop, ctx.bindings):
        return
    body_text = ctx.parsed.text_of(body) or ""
    if not any(method in body_text for method in ctx.active):
        return
    if ctx.has_pipe and any(a.type == "with_statement" and _is_pipeline_with(a) for a in ancestors(loop)):
        return
    if not (targets := frozenset(target_names(ctx.parsed, left))):
        return
    select_vars: dict[str, bool] = {}
    for node in _loop_owned_nodes(body, check_pipeline=ctx.has_pipe):
        if ctx.can_sa and node.type == "assignment":
            _update_select_vars(ctx.parsed, node, select_vars, targets)
        elif node.type == "call" and (finding := _call_finding(ctx, loop, node, select_vars, targets)) is not None:
            yield finding


def check_loop_queries(parsed: ParsedFile) -> list[Finding]:
    if parsed.language in SCRIPT_LANGUAGES:
        return script_loop_findings(parsed)
    if parsed.language != "python" or not (loops := parsed.nodes_of("for_statement")) or parsed.is_test:
        return []
    text = parsed.text
    can_sa = "select" in text and ("execute" in text or "scalar" in text)
    can_sess = "Session" in text and "get" in text
    can_db = "fetch" in text and any(tok in text for tok in DB_TEXT_TOKENS)
    can_red = any(tok in text for tok in REDIS_TEXT_TOKENS) and any(tok in text for tok in REDIS_METHOD_TOKENS)
    if not (can_sa or can_sess or can_db or can_red):
        return []
    active = (
        (SA_EXEC_METHODS if can_sa else frozenset())
        | ({"get"} if can_sess else frozenset())
        | (ASYNCPG_METHODS if can_db else frozenset())
        | (REDIS_METHODS if can_red else frozenset())
    )
    bindings = import_bindings(parsed)
    has_db = can_db and any(t.partition(".")[0] in DB_IMPORT_ROOTS for t in bindings.values())
    ctx = _ScanCtx(parsed, bindings, ScopeCache(parsed, bindings), active, can_sa, has_db, "pipeline" in text)
    findings = [f for loop in loops for f in _loop_findings(ctx, loop)]
    return sorted(findings, key=lambda finding: finding.line) if len(findings) > 1 else findings


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Loop N+1 Database and Redis Queries",
    summary=(
        "Database and Redis read queries inside Python for loops referencing loop targets (SQLAlchemy, asyncpg/psycopg, "
        "Redis outside pipeline()), plus JS/TS awaited Prisma, Drizzle/SQL, Redis (error), and fetch (warning) N+1 "
        "calls inside for/for..of/while loops, and unbounded prisma.findMany() without take in route handlers "
        "(warning). Tests are exempt."
    ),
    run=check_loop_queries,
)
