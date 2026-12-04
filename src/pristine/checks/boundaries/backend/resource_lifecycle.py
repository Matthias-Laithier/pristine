from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.backend.settings_providers import (
    STOP_SCOPE_KINDS,
    local_settings_classes,
    provider_findings,
)
from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of
from pristine.syntax.python_calls import import_bindings, qualified_callee

CHECK_ID = "SAFE-28"
EXEMPT_FILES = frozenset({"__main__.py"})
EXEMPT_DIRS = frozenset({"scripts"})
ROUTE_METHODS = frozenset({"get", "post", "put", "patch", "delete", "options", "head", "api_route"})
ROUTE_RECEIVERS = frozenset({"app", "router"})
ROUTE_RECEIVER_SUFFIXES = ("_app", "_router")
HEAVYWEIGHT_FACTORIES = frozenset(
    {"sqlalchemy.create_engine", "sqlalchemy.ext.asyncio.create_async_engine", "asyncpg.create_pool"}
    | {"psycopg_pool.ConnectionPool", "psycopg_pool.AsyncConnectionPool", "pymongo.MongoClient"}
    | {"motor.motor_asyncio.AsyncIOMotorClient", "redis.Redis", "redis.from_url", "redis.Redis.from_url"}
    | {"redis.asyncio.Redis", "redis.asyncio.from_url", "redis.asyncio.Redis.from_url", "redis.ConnectionPool"}
    | {"httpx.AsyncClient", "httpx.Client", "aiohttp.ClientSession", "requests.Session"}
    | {"openai.OpenAI", "openai.AsyncOpenAI", "anthropic.Anthropic", "anthropic.AsyncAnthropic", "mistralai.Mistral"}
    | {"qdrant_client.QdrantClient", "qdrant_client.AsyncQdrantClient", "boto3.Session", "boto3.client"}
)
HEAVYWEIGHT_PREFIXES = frozenset(
    ".".join(p[:i]) for t in HEAVYWEIGHT_FACTORIES for p in (t.split("."),) for i in range(1, len(p) + 1)
)


def _is_exempt_path(parsed: ParsedFile) -> bool:
    if parsed.is_test:
        return True
    path = parsed.path
    if path.endswith("__main__.py") and parsed.pure_path.name in EXEMPT_FILES:
        return True
    return "scripts" in path.lower() and any(p.lower() in EXEMPT_DIRS for p in parsed.pure_path.parts[:-1])


def _is_route_decorator(decorator: Node) -> bool:
    expr = decorator.named_children[0] if decorator.named_children else None
    if expr is None or expr.type != "call":
        return False
    receiver, dot, method = callee_of(expr).rpartition(".")
    tail = receiver.rsplit(".", 1)[-1].lower()
    return bool(dot) and method in ROUTE_METHODS and (tail in ROUTE_RECEIVERS or tail.endswith(ROUTE_RECEIVER_SUFFIXES))


def _is_route_function(function: Node) -> bool:
    parent = function.parent
    return (
        parent is not None
        and parent.type == "decorated_definition"
        and any(_is_route_decorator(c) for c in parent.named_children if c.type == "decorator")
    )


def _enclosing_loop_or_function(node: Node) -> tuple[bool, Node | None]:
    child, current, in_loop = node, node.parent, False
    while current is not None:
        if current.type == "function_definition" and child == current.child_by_field_name("parameters"):
            child, current = current, current.parent
            continue
        if current.type in STOP_SCOPE_KINDS:
            return in_loop, current if current.type == "function_definition" else None
        if (current.type == "for_statement" and child != current.child_by_field_name("right")) or (
            current.type == "while_statement"
        ):
            in_loop = True
        child, current = current, current.parent
    return in_loop, None


def _call_site_findings(
    parsed: ParsedFile, bindings: dict[str, str], local_settings: frozenset[str], candidate_heads: set[str]
) -> Iterator[Finding]:
    for call in parsed.nodes_of("call"):
        callee = callee_of(call)
        if callee.partition(".")[0] not in candidate_heads:
            continue
        qualified = qualified_callee(callee, bindings)
        label = qualified if qualified in HEAVYWEIGHT_FACTORIES else (callee if callee in local_settings else None)
        if label is None:
            continue
        in_loop, enclosing_fn = _enclosing_loop_or_function(call)
        if in_loop:
            msg = f"heavyweight resource '{label}()' constructed inside a loop; construct once outside the loop or in lifespan and reuse it"
            yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.ERROR, msg)
        elif enclosing_fn is not None and _is_route_function(enclosing_fn):
            msg = f"heavyweight resource '{label}()' constructed inside a route handler; construct once in app lifespan and inject via Depends"
            yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.ERROR, msg)


def _has_call_context(parsed: ParsedFile) -> bool:
    return bool(
        parsed.nodes_of("for_statement")
        or parsed.nodes_of("while_statement")
        or parsed.nodes_of("decorated_definition")
    )


def check_resource_lifecycle(parsed: ParsedFile) -> list[Finding]:
    if parsed.language != "python" or _is_exempt_path(parsed):
        return []
    if not parsed.nodes_of("import_statement") and not parsed.nodes_of("import_from_statement"):
        return []
    has_ctx, has_settings = _has_call_context(parsed), "Settings" in parsed.text
    if not has_settings and not has_ctx:
        return []
    bindings = import_bindings(parsed)
    local_settings = (
        local_settings_classes(parsed, bindings)
        if has_settings and "BaseSettings" in parsed.text and parsed.nodes_of("class_definition")
        else frozenset()
    )
    heads = {k for k, v in bindings.items() if v in HEAVYWEIGHT_PREFIXES} | local_settings if has_ctx else set[str]()
    findings = [
        *(_call_site_findings(parsed, bindings, local_settings, heads) if heads and parsed.nodes_of("call") else ()),
        *(provider_findings(parsed, CHECK_ID, bindings, local_settings, _is_route_function) if has_settings else ()),
    ]
    return sorted(findings, key=lambda finding: finding.line) if len(findings) > 1 else findings


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Per-Request and Uncached Backend Resources",
    summary=(
        "Flags heavyweight database/cache/HTTP/SDK client or BaseSettings construction inside loops or FastAPI "
        "route handlers, and uncached BaseSettings provider functions missing @lru_cache/@cache. "
        "Tests, scripts/, and __main__.py are exempt."
    ),
    run=check_resource_lifecycle,
)
