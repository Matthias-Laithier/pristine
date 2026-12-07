lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import requiring
from pristine.clients.script_calls import (
    DECLARATION_FIELDS,
    SCOPE_PARAM_FIELDS,
    bound_names,
    declaration_names,
    function_var_names,
    script_bindings,
    script_scopes,
)
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.calls import callee_of, compact_str
from pristine.syntax.nodes import FUNCTION_KINDS, NESTED_SCOPE_KINDS
from pristine.syntax.parsing import ParsedFile, function_name, is_async, line_of
from pristine.syntax.python_calls import EXTERNAL_CALLS, import_bindings, qualified_callee
from pristine.syntax.python_scopes import ancestors

CHECK_ID = "SAFE-7"
SCRIPT_FUNCTION_KINDS = FUNCTION_KINDS | {"generator_function"}
SYNC_HTTPX_CALLS = frozenset(
    {
        "httpx.get",
        "httpx.post",
        "httpx.put",
        "httpx.patch",
        "httpx.delete",
        "httpx.head",
        "httpx.options",
        "httpx.request",
        "httpx.Client",
    }
)
SYNC_SDK_CALLS = frozenset(
    {
        "openai.OpenAI",
        "anthropic.Anthropic",
        "boto3.client",
        "boto3.resource",
        "redis.Redis",
        "redis.from_url",
        "pymongo.MongoClient",
        "sqlite3.connect",
        "sqlalchemy.create_engine",
        "qdrant_client.QdrantClient",
    }
)
BLOCKING_CALLS = frozenset(EXTERNAL_CALLS) | SYNC_HTTPX_CALLS | SYNC_SDK_CALLS | {"time.sleep", "psycopg2.connect"}
BLOCKING_ROOTS = frozenset({call.partition(".")[0] for call in BLOCKING_CALLS})
OFFLOAD_CALLS = frozenset({"asyncio.to_thread", "anyio.to_thread.run_sync"})
SYNC_FS_METHODS = frozenset(
    {"readFileSync", "writeFileSync", "appendFileSync", "readdirSync", "statSync", "lstatSync", "accessSync"}
    | {"existsSync", "unlinkSync", "mkdirSync", "rmSync", "renameSync", "copyFileSync", "openSync", "closeSync"}
    | {"readSync", "writeSync", "realpathSync", "readlinkSync", "fsyncSync"}
)


def _may_block_async(parsed: ParsedFile) -> bool:
    text = parsed.text
    if parsed.language == "python":
        return "async" in text and "call" in parsed.nodes_by_type and any(root in text for root in BLOCKING_ROOTS)
    return parsed.language in SCRIPT_LANGUAGES and "Sync" in text and "async" in text and "fs" in text


def _enclosing_script_function(node: Node) -> Node | None:
    scope = node.parent
    while scope is not None and scope.type not in SCRIPT_FUNCTION_KINDS:
        scope = scope.parent
    return scope


def is_script_async(function: Node | None) -> bool:
    return function is not None and any(child.type == "async" for child in function.children)


def _possible_shadowing(parsed: ParsedFile, names: set[str]) -> set[str]:
    by_type = parsed.nodes_by_type
    shadowed: set[str] = set()
    for kind in DECLARATION_FIELDS:
        for node in by_type.get(kind, ()):
            shadowed.update(names & declaration_names(node, include_imports=False))
    for kind, field in SCOPE_PARAM_FIELDS.items():
        for node in by_type.get(kind, ()):
            shadowed.update(names & bound_names(node.child_by_field_name(field)))
            shadowed.update(names & function_var_names(node))
    for kind in FUNCTION_KINDS:
        for node in by_type.get(kind, ()):
            params = node.child_by_field_name("parameters") or node.child_by_field_name("parameter")
            shadowed.update(names & bound_names(params))
    return shadowed


def script_blocking_findings(parsed: ParsedFile) -> list[Finding]:
    bindings = {
        name: target
        for name, target in script_bindings(parsed).items()
        if target.partition("/")[0] in {"fs", "node:fs"}
    }
    if not bindings:
        return []
    candidates: list[tuple[Node, str]] = []
    for call in parsed.nodes_of("call_expression"):
        raw = parsed.text_of(call.child_by_field_name("function")) or ""
        head, _, tail = raw.partition(".")
        if (target := bindings.get(head)) is None:
            continue
        qualified = target + ("/" + tail.replace(".", "/") if tail else "")
        method = qualified.replace("/default/", "/").partition("/")[2]
        if method in SYNC_FS_METHODS and is_script_async(_enclosing_script_function(call)):
            candidates.append((call, head))
    if not candidates:
        return []
    possible = _possible_shadowing(parsed, {head for _, head in candidates})
    scopes = script_scopes(parsed)
    findings = []
    for call, head in candidates:
        if head not in possible or not scopes.is_shadowed(call, head, include_imports=False):
            message = (
                f"'{callee_of(call)}' blocks the event loop inside an async function; await a Node fs/promises API"
            )
            findings.append(Finding(parsed.path, line_of(call), CHECK_ID, Severity.ERROR, message))
    return findings


def _blocking_scope(call: Node, bindings: dict[str, str]) -> Node | None:
    child = call
    for parent in ancestors(call):
        if parent.type in NESTED_SCOPE_KINDS:
            return parent if is_async(parent) and child == parent.child_by_field_name("body") else None
        if parent.type == "call" and _is_offload(parent, bindings):
            return None
        child = parent
    return None


def _is_offload(call: Node, bindings: dict[str, str]) -> bool:
    callee = callee_of(call)
    return callee.endswith(".run_in_executor") or qualified_callee(callee, bindings) in OFFLOAD_CALLS


def _python_blocking_findings(parsed: ParsedFile) -> list[Finding]:
    if not any(is_async(fn) for fn in parsed.nodes_of("function_definition")):
        return []
    bindings = import_bindings(parsed)
    blocking = {name: target for name, target in bindings.items() if target.partition(".")[0] in BLOCKING_ROOTS}
    if not blocking:
        return []
    findings: list[tuple[Node, Finding]] = []
    for call in parsed.nodes_of("call"):
        callee = compact_str(parsed.text_of(call.child_by_field_name("function")) or "")
        if (
            qualified_callee(callee, blocking) not in BLOCKING_CALLS
            or (scope := _blocking_scope(call, bindings)) is None
        ):
            continue
        message = (
            f"'{callee}' blocks the event loop inside async function '{function_name(scope)}'; "
            "await an async API, or offload the call with asyncio.to_thread"
        )
        findings.append((call, Finding(parsed.path, line_of(call), CHECK_ID, Severity.ERROR, message)))
    findings.sort(key=lambda item: (item[1].line, -item[0].end_byte, item[0].start_byte))
    return [finding for _, finding in findings]


def check_async_blocking(parsed: ParsedFile) -> list[Finding]:
    if parsed.language in SCRIPT_LANGUAGES:
        return script_blocking_findings(parsed)
    return _python_blocking_findings(parsed) if parsed.language == "python" else []


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Blocking Async Calls",
    summary=(
        "Python blocking calls made directly in an async def: time.sleep, requests, synchronous httpx, urlopen, "
        "subprocess, smtplib, socket.create_connection, psycopg2.connect, and synchronous AI/DB/Redis/cloud SDK "
        "constructors or calls (openai.OpenAI, anthropic.Anthropic, boto3.client/resource, redis.Redis/from_url, "
        "pymongo.MongoClient, sqlite3.connect, sqlalchemy.create_engine, qdrant_client.QdrantClient). Calls offloaded "
        "to a thread are exempt. JS/TS imported Node fs synchronous IO in async functions; nested synchronous "
        "callbacks are exempt."
    ),
    run=requiring(_may_block_async, check_async_blocking),
)
