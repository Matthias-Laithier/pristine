from collections.abc import Iterator
from pathlib import PurePath

lazy from tree_sitter import Node

from pristine.checks.boundaries.backend.settings_providers import (
    STOP_SCOPE_KINDS,
    local_settings_classes,
    provider_findings,
)
from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import heads, mentions_any, requiring
from pristine.files.path_roles import is_test_path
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
REQUIRED_TEXT = {"python": (*heads(HEAVYWEIGHT_FACTORIES), "BaseSettings", "Settings")}


def _is_exempt_path(path: str) -> bool:
    pure = PurePath(path)
    return is_test_path(pure) or pure.name in EXEMPT_FILES or any(p.lower() in EXEMPT_DIRS for p in pure.parts[:-1])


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
        and any(_is_route_decorator(child) for child in parent.named_children if child.type == "decorator")
    )


def _enclosing_loop_or_function(node: Node) -> tuple[bool, Node | None]:
    child, current, in_loop = node, node.parent, False
    while current is not None:
        if current.type == "function_definition" and child == current.child_by_field_name("parameters"):
            child, current = current, current.parent
            continue
        if current.type in STOP_SCOPE_KINDS:
            return in_loop, current if current.type == "function_definition" else None
        if (
            current.type == "for_statement" and child != current.child_by_field_name("right")
        ) or current.type == "while_statement":
            in_loop = True
        child, current = current, current.parent
    return in_loop, None


def _call_site_findings(
    parsed: ParsedFile, bindings: dict[str, str], local_settings: frozenset[str]
) -> Iterator[Finding]:
    for call in parsed.nodes_of("call"):
        callee = callee_of(call)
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


def check_resource_lifecycle(parsed: ParsedFile) -> list[Finding]:
    if parsed.language != "python" or _is_exempt_path(parsed.path):
        return []
    bindings = import_bindings(parsed)
    local_settings = local_settings_classes(parsed, bindings)
    findings = [
        *_call_site_findings(parsed, bindings, local_settings),
        *provider_findings(parsed, CHECK_ID, bindings, local_settings, _is_route_function),
    ]
    return sorted(findings, key=lambda finding: finding.line)


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Per-Request and Uncached Backend Resources",
    summary=(
        "Flags heavyweight database/cache/HTTP/SDK client or BaseSettings construction inside loops or FastAPI "
        "route handlers, and uncached BaseSettings provider functions missing @lru_cache/@cache. "
        "Tests, scripts/, and __main__.py are exempt."
    ),
    run=requiring(mentions_any(REQUIRED_TEXT), check_resource_lifecycle),
)
