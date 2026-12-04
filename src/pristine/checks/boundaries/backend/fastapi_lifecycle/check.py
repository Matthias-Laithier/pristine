from collections.abc import Iterator
from pathlib import PurePath

lazy from tree_sitter import Node

from pristine.checks.boundaries.backend.fastapi_lifecycle.lifespan import (
    SCOPE_BREAK,
    arg_targets,
    lifespan_findings,
)
from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.files.path_roles import is_test_path
from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, function_name, line_of, node_text, owned_nodes, subtree_nodes
from pristine.syntax.python_calls import import_bindings, keyword_values, positional_arguments, qualified_callee
from pristine.syntax.python_strings import is_constant_string

CHECK_ID = "SAFE-30"
ROUTE_METHODS = frozenset({"get", "post", "put", "patch", "delete", "options", "head", "api_route"})
SPECIFIC_SCOPED = frozenset({"AsyncSession", "AsyncConnection", "AsyncClient", "ClientSession"})
GENERIC_SCOPED_ROOTS = {
    "Client": frozenset({"httpx", "requests", "aiohttp", "openai", "anthropic", "qdrant_client", "redis"}),
    "Session": frozenset({"sqlalchemy", "sqlmodel", "requests", "aiohttp", "boto3"}),
    "Connection": frozenset({"sqlalchemy", "asyncpg", "psycopg", "psycopg2", "aiosqlite", "sqlite3"}),
}
ALL_SCOPED = SPECIFIC_SCOPED | frozenset(GENERIC_SCOPED_ROOTS)
EV_MSG = "deprecated '@on_event' hook (silently ignored when lifespan is set); use an '@asynccontextmanager' lifespan"
CORS_MSG = "CORSMiddleware sets allow_credentials=True with wildcard allow_origins '*'; list explicit origins"
BG_MSG = "passes request-scoped dependency '{name}' into BackgroundTasks (closed before the task runs); open a fresh session/client inside the task"
UP_MSG = "unbounded '{callee}()' reads upload into memory; stream chunks or check content-length / MAX_SIZE"
REQ = {"python": ("BackgroundTasks", "on_event", "add_middleware", "asynccontextmanager", "UploadFile")}


def _type_names(node: Node | None) -> set[str]:
    nodes = () if node is None else subtree_nodes(node)
    return {
        t
        for c in nodes
        if c.type == "identifier"
        and (c.parent is None or c.parent.type != "attribute" or c == c.parent.child_by_field_name("attribute"))
        and (t := node_text(c)) is not None
    }


def _param_info(param: Node) -> tuple[str, set[str], Node | None]:
    name_node = param.child_by_field_name("name")
    if name_node is None and param.type == "typed_parameter":
        name_node = next((c for c in param.named_children if c.type == "identifier"), None)
    return (
        node_text(name_node) or "",
        _type_names(param.child_by_field_name("type")),
        param.child_by_field_name("value"),
    )


def _is_depends(node: Node | None, bindings: dict[str, str]) -> bool:
    if node is None or node.type != "call":
        return False
    raw = callee_of(node)
    return (
        raw.rsplit(".", 1)[-1] == "Depends" or (qualified_callee(raw, bindings) or "").rsplit(".", 1)[-1] == "Depends"
    )


def _is_scoped(types: set[str], default: Node | None, bindings: dict[str, str], import_roots: frozenset[str]) -> bool:
    if types & SPECIFIC_SCOPED:
        return True
    has_dep = "Depends" in types or _is_depends(default, bindings)
    generic_hits = types & GENERIC_SCOPED_ROOTS.keys()
    if generic_hits and (has_dep or any(import_roots & GENERIC_SCOPED_ROOTS[name] for name in generic_hits)):
        return True
    return (
        _is_depends(default, bindings)
        and default is not None
        and bool(_type_names(default.child_by_field_name("arguments")) & ALL_SCOPED)
    )


def _is_unbounded_upload_read(args: Node | None) -> bool:
    if args is None:
        return False
    items = [child for child in args.named_children if child.type != "comment"]
    if not items:
        return True
    if len(items) == 1:
        val = items[0].child_by_field_name("value") if items[0].type == "keyword_argument" else items[0]
        return (node_text(val) or "").strip("() ") == "-1"
    return False


def _route_findings(
    parsed: ParsedFile, body: Node, params: list[tuple[str, set[str], Node | None]], bindings: dict[str, str]
) -> Iterator[Finding]:
    import_roots = frozenset(target.partition(".")[0] for target in bindings.values())
    bg = {n for n, t, _ in params if n and "BackgroundTasks" in t}
    scoped = {n for n, t, d in params if n and _is_scoped(t, d, bindings, import_roots)}
    uploads = {n for n, t, _ in params if n and "UploadFile" in t}
    text = node_text(body) or ""
    guarded = "MAX_" in text or any(k in text.lower() for k in ("max_size", "content-length", "content_length"))
    for node in owned_nodes(body, SCOPE_BREAK):
        if node.type != "call":
            continue
        callee, args = callee_of(node), node.child_by_field_name("arguments")
        is_bg = bool(bg and scoped) and callee.endswith(".add_task") and callee.removesuffix(".add_task") in bg
        for name in arg_targets(node, frozenset({"identifier"}), scoped) if is_bg else []:
            yield Finding(parsed.path, line_of(node), CHECK_ID, Severity.ERROR, BG_MSG.format(name=name))
        is_up = not guarded and callee.endswith(".read") and callee.removesuffix(".read") in uploads
        if is_up and _is_unbounded_upload_read(args):
            yield Finding(parsed.path, line_of(node), CHECK_ID, Severity.WARNING, UP_MSG.format(callee=callee))


def _is_star(n: Node) -> bool:
    content = "".join(node_text(c) or "" for c in n.named_children if c.type == "string_content")
    return n.type == "string" and is_constant_string(n) and content == "*"


def _cors_and_events(parsed: ParsedFile, bindings: dict[str, str]) -> Iterator[Finding]:
    has_fa = any(t == "fastapi" or t.startswith("fastapi.") for t in bindings.values())
    for dec in parsed.nodes_of("decorator") if has_fa else []:
        expr = dec.named_children[0] if dec.named_children else None
        callee = callee_of(expr) if expr is not None and expr.type == "call" else ""
        if "." in callee and callee.rsplit(".", 1)[-1] == "on_event":
            yield Finding(parsed.path, line_of(dec), CHECK_ID, Severity.ERROR, EV_MSG)
    for call in parsed.nodes_of("call"):
        callee, args_node = callee_of(call), call.child_by_field_name("arguments")
        if "." not in callee or callee.rsplit(".", 1)[-1] != "add_middleware" or args_node is None:
            continue
        kw, pos = keyword_values(args_node.named_children), positional_arguments(args_node.named_children)
        mw = node_text(pos[0] if pos else kw.get("middleware_class")) or ""
        creds, origins = kw.get("allow_credentials"), kw.get("allow_origins")
        is_cors = (qualified_callee(mw, bindings) or mw).rsplit(".", 1)[-1] == "CORSMiddleware"
        has_star = origins is not None and any(_is_star(i) for i in subtree_nodes(origins))
        if is_cors and creds is not None and creds.type == "true" and has_star:
            yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.ERROR, CORS_MSG)


def _function_findings(parsed: ParsedFile, function: Node, bindings: dict[str, str]) -> Iterator[Finding]:
    body, parent = function.child_by_field_name("body"), function.parent
    if body is None or parent is None or parent.type != "decorated_definition":
        return
    exprs = [c.named_children[0] for c in parent.named_children if c.type == "decorator" and c.named_children]
    decs = [(e.type == "call", callee_of(e) if e.type == "call" else (node_text(e) or "")) for e in exprs]
    params_node = function.child_by_field_name("parameters")
    params = [] if params_node is None else [_param_info(p) for p in params_node.named_children]
    if any(is_call and "." in raw and raw.rsplit(".", 1)[-1] in ROUTE_METHODS for is_call, raw in decs):
        yield from _route_findings(parsed, body, params, bindings)
    ctx_names = {r.rsplit(".", 1)[-1] for _, r in decs} | {qualified_callee(r, bindings) for _, r in decs}
    is_ctx = "asynccontextmanager" in ctx_names or "contextlib.asynccontextmanager" in ctx_names
    if is_ctx and (function_name(function) == "lifespan" or any("FastAPI" in t for _, t, _ in params)):
        yield from lifespan_findings(parsed, body, bindings, CHECK_ID)


def check_fastapi_lifecycle(parsed: ParsedFile) -> list[Finding]:
    if parsed.language != "python" or is_test_path(PurePath(parsed.path)):
        return []
    bindings = import_bindings(parsed)
    fn_hits = [f for fn in parsed.nodes_of("function_definition") for f in _function_findings(parsed, fn, bindings)]
    return sorted([*_cors_and_events(parsed, bindings), *fn_hits], key=lambda finding: finding.line)


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="FastAPI Lifecycle, BackgroundTasks, and CORS Safety",
    summary=(
        "FastAPI request-scoped deps in BackgroundTasks, deprecated @*.on_event, CORSMiddleware wildcard+credentials, "
        "unclosed lifespan resources before yield, and unbounded UploadFile.read(). Tests are exempt."
    ),
    run=requiring(mentions_any(REQ), check_fastapi_lifecycle),
)
