from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.backend.fastapi_lifecycle.lifespan import SCOPE_BREAK, arg_targets, lifespan_findings
from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, function_name, line_of, owned_nodes, subtree_nodes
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
UPLOAD_GUARDS = ("max_size", "content-length", "content_length")
IDENT_SET = frozenset({"identifier"})
EV_MSG = "deprecated '@on_event' hook (silently ignored when lifespan is set); use an '@asynccontextmanager' lifespan"
CORS_MSG = "CORSMiddleware sets allow_credentials=True with wildcard allow_origins '*'; list explicit origins"
BG_MSG = "passes request-scoped dependency '{name}' into BackgroundTasks (closed before the task runs); open a fresh session/client inside the task"
UP_MSG = "unbounded '{callee}()' reads upload into memory; stream chunks or check content-length / MAX_SIZE"


def _type_names(parsed: ParsedFile, node: Node | None) -> set[str]:
    t, nodes = parsed.text_of, () if node is None else subtree_nodes(node)
    return {
        name
        for c in nodes
        if c.type == "identifier"
        and (c.parent is None or c.parent.type != "attribute" or c == c.parent.child_by_field_name("attribute"))
        and (name := t(c)) is not None
    }


def _param_info(parsed: ParsedFile, param: Node) -> tuple[str, set[str], Node | None]:
    name = param.child_by_field_name("name")
    if name is None and param.type == "typed_parameter":
        name = next((c for c in param.named_children if c.type == "identifier"), None)
    return (
        parsed.text_of(name) or "",
        _type_names(parsed, param.child_by_field_name("type")),
        param.child_by_field_name("value"),
    )


def _is_depends(node: Node | None, bindings: dict[str, str]) -> bool:
    if node is None or node.type != "call":
        return False
    raw = callee_of(node)
    return (
        raw.rsplit(".", 1)[-1] == "Depends" or (qualified_callee(raw, bindings) or "").rsplit(".", 1)[-1] == "Depends"
    )


def _is_scoped(
    parsed: ParsedFile, types: set[str], default: Node | None, bindings: dict[str, str], roots: frozenset[str]
) -> bool:
    if types & SPECIFIC_SCOPED:
        return True
    has_dep = "Depends" in types or _is_depends(default, bindings)
    generic_hits = types & GENERIC_SCOPED_ROOTS.keys()
    if generic_hits and (has_dep or any(roots & GENERIC_SCOPED_ROOTS[name] for name in generic_hits)):
        return True
    return (
        _is_depends(default, bindings)
        and default is not None
        and bool(_type_names(parsed, default.child_by_field_name("arguments")) & ALL_SCOPED)
    )


def _is_unbounded_upload_read(parsed: ParsedFile, args: Node | None) -> bool:
    if args is None:
        return False
    items = [c for c in args.named_children if c.type != "comment"]
    if not items:
        return True
    val = items[0].child_by_field_name("value") if items[0].type == "keyword_argument" else items[0]
    return len(items) == 1 and (parsed.text_of(val) or "").strip("() ") == "-1"


def _route_findings(
    parsed: ParsedFile,
    body: Node,
    params: list[tuple[str, set[str], Node | None]],
    bindings: dict[str, str],
    roots: frozenset[str],
) -> Iterator[Finding]:
    bg = {n for n, t, _ in params if n and "BackgroundTasks" in t}
    uploads = {n for n, t, _ in params if n and "UploadFile" in t}
    if not bg and not uploads:
        return
    scoped = {n for n, t, d in params if n and _is_scoped(parsed, t, d, bindings, roots)} if bg else set[str]()
    body_text = parsed.text_of(body) or "" if uploads else ""
    guarded = "MAX_" in body_text or any(k in body_text.lower() for k in UPLOAD_GUARDS) if uploads else True
    if not (bg and scoped) and guarded:
        return
    for node in owned_nodes(body, SCOPE_BREAK):
        if node.type != "call":
            continue
        callee, args = callee_of(node), node.child_by_field_name("arguments")
        is_bg = bool(bg and scoped) and callee.endswith(".add_task") and callee.removesuffix(".add_task") in bg
        for name in arg_targets(parsed, node, IDENT_SET, scoped) if is_bg else ():
            yield Finding(parsed.path, line_of(node), CHECK_ID, Severity.ERROR, BG_MSG.format(name=name))
        is_up = not guarded and callee.endswith(".read") and callee.removesuffix(".read") in uploads
        if is_up and _is_unbounded_upload_read(parsed, args):
            yield Finding(parsed.path, line_of(node), CHECK_ID, Severity.WARNING, UP_MSG.format(callee=callee))


def _is_star(parsed: ParsedFile, n: Node) -> bool:
    content = "".join(parsed.text_of(c) or "" for c in n.named_children if c.type == "string_content")
    return n.type == "string" and is_constant_string(n) and content == "*"


def _cors_and_events(
    parsed: ParsedFile, bindings: dict[str, str], *, has_ev: bool, has_cors: bool
) -> Iterator[Finding]:
    has_fa = has_ev and any(t == "fastapi" or t.startswith("fastapi.") for t in bindings.values())
    for dec in parsed.nodes_of("decorator") if has_fa else ():
        expr = dec.named_children[0] if dec.named_children else None
        callee = callee_of(expr) if expr is not None and expr.type == "call" else ""
        if "." in callee and callee.rsplit(".", 1)[-1] == "on_event":
            yield Finding(parsed.path, line_of(dec), CHECK_ID, Severity.ERROR, EV_MSG)
    for call in parsed.nodes_of("call") if has_cors else ():
        func, args_node = call.child_by_field_name("function"), call.child_by_field_name("arguments")
        if args_node is None or func is None or func.type != "attribute":
            continue
        if parsed.text_of(func.child_by_field_name("attribute")) != "add_middleware":
            continue
        kw, pos = keyword_values(args_node.named_children), positional_arguments(args_node.named_children)
        mw = parsed.text_of(pos[0] if pos else kw.get("middleware_class")) or ""
        creds, origins = kw.get("allow_credentials"), kw.get("allow_origins")
        is_cors = (qualified_callee(mw, bindings) or mw).rsplit(".", 1)[-1] == "CORSMiddleware"
        has_star = origins is not None and any(_is_star(parsed, i) for i in subtree_nodes(origins))
        if is_cors and creds is not None and creds.type == "true" and has_star:
            yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.ERROR, CORS_MSG)


def _function_findings(
    parsed: ParsedFile, dec_def: Node, bindings: dict[str, str], roots: frozenset[str]
) -> Iterator[Finding]:
    fn = dec_def.child_by_field_name("definition")
    body = None if fn is None or fn.type != "function_definition" else fn.child_by_field_name("body")
    if fn is None or body is None:
        return
    exprs = [c.named_children[0] for c in dec_def.named_children if c.type == "decorator" and c.named_children]
    decs = [(e.type == "call", callee_of(e) if e.type == "call" else (parsed.text_of(e) or "")) for e in exprs]
    is_route = any(is_call and "." in raw and raw.rsplit(".", 1)[-1] in ROUTE_METHODS for is_call, raw in decs)
    ctx_names = {r.rsplit(".", 1)[-1] for _, r in decs} | {qualified_callee(r, bindings) for _, r in decs}
    is_ctx = "asynccontextmanager" in ctx_names or "contextlib.asynccontextmanager" in ctx_names
    if not is_route and not is_ctx:
        return
    params_node = fn.child_by_field_name("parameters")
    params = [] if params_node is None else [_param_info(parsed, p) for p in params_node.named_children]
    if is_route:
        yield from _route_findings(parsed, body, params, bindings, roots)
    if is_ctx and (function_name(fn) == "lifespan" or any("FastAPI" in t for _, t, _ in params)):
        yield from lifespan_findings(parsed, body, bindings, CHECK_ID)


def check_fastapi_lifecycle(parsed: ParsedFile) -> list[Finding]:
    if parsed.language != "python" or parsed.is_test:
        return []
    text = parsed.text
    has_bg = "BackgroundTasks" in text and "add_task" in text
    has_up = "UploadFile" in text and "read" in text
    has_ev = "on_event" in text and "fastapi" in text
    has_cors = "add_middleware" in text and "CORSMiddleware" in text and "allow_credentials" in text and "*" in text
    has_life = "asynccontextmanager" in text and "yield" in text and ("lifespan" in text or "FastAPI" in text)
    if not (has_bg or has_up or has_ev or has_cors or has_life):
        return []
    bindings = import_bindings(parsed)
    findings = list(_cors_and_events(parsed, bindings, has_ev=has_ev, has_cors=has_cors))
    if (has_bg or has_up or has_life) and (decorated := parsed.nodes_of("decorated_definition")):
        roots = frozenset(t.partition(".")[0] for t in bindings.values()) if has_bg else frozenset()
        findings.extend(f for dec in decorated for f in _function_findings(parsed, dec, bindings, roots))
    return sorted(findings, key=lambda finding: finding.line) if len(findings) > 1 else findings


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="FastAPI Lifecycle, BackgroundTasks, and CORS Safety",
    summary=(
        "FastAPI request-scoped deps in BackgroundTasks, deprecated @*.on_event, CORSMiddleware wildcard+credentials, "
        "unclosed lifespan resources before yield, and unbounded UploadFile.read(). Tests are exempt."
    ),
    run=check_fastapi_lifecycle,
)
