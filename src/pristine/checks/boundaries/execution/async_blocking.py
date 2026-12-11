lazy from tree_sitter import Node

from pristine.checks.boundaries.execution.async_blocking_python import may_block_python, python_blocking_findings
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
from pristine.syntax.calls import callee_of
from pristine.syntax.nodes import FUNCTION_KINDS
from pristine.syntax.parsing import ParsedFile, line_of

CHECK_ID = "SAFE-7"
SCRIPT_FUNCTION_KINDS = FUNCTION_KINDS | {"generator_function"}
SYNC_FS_METHODS = frozenset(
    {"readFileSync", "writeFileSync", "appendFileSync", "readdirSync", "statSync", "lstatSync", "accessSync"}
    | {"existsSync", "unlinkSync", "mkdirSync", "rmSync", "renameSync", "copyFileSync", "openSync", "closeSync"}
    | {"readSync", "writeSync", "realpathSync", "readlinkSync", "fsyncSync"}
)
SYNC_CHILD_PROCESS_METHODS = frozenset({"execSync", "spawnSync", "execFileSync"})
SYNC_CRYPTO_METHODS = frozenset({"pbkdf2Sync", "scryptSync"})
SYNC_ZLIB_METHODS = frozenset({"gzipSync", "gunzipSync", "deflateSync", "inflateSync"})
SYNC_NODE_MODULES: dict[str, frozenset[str]] = {
    "fs": SYNC_FS_METHODS,
    "node:fs": SYNC_FS_METHODS,
    "child_process": SYNC_CHILD_PROCESS_METHODS,
    "node:child_process": SYNC_CHILD_PROCESS_METHODS,
    "crypto": SYNC_CRYPTO_METHODS,
    "node:crypto": SYNC_CRYPTO_METHODS,
    "zlib": SYNC_ZLIB_METHODS,
    "node:zlib": SYNC_ZLIB_METHODS,
}
SCRIPT_MODULE_HINTS = ("fs", "child_process", "crypto", "zlib")


def _may_block_async(parsed: ParsedFile) -> bool:
    if parsed.language == "python":
        return may_block_python(parsed)
    text = parsed.text
    return (
        parsed.language in SCRIPT_LANGUAGES
        and "Sync" in text
        and "async" in text
        and any(mod in text for mod in SCRIPT_MODULE_HINTS)
    )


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
        if target.partition("/")[0] in SYNC_NODE_MODULES
    }
    if not bindings:
        return []
    candidates: list[tuple[Node, str, str]] = []
    for call in parsed.nodes_of("call_expression"):
        raw = parsed.text_of(call.child_by_field_name("function")) or ""
        head, _, tail = raw.partition(".")
        if (target := bindings.get(head)) is None:
            continue
        mod = target.partition("/")[0]
        qualified = target + ("/" + tail.replace(".", "/") if tail else "")
        method = qualified.replace("/default/", "/").partition("/")[2]
        if method in SYNC_NODE_MODULES[mod] and is_script_async(_enclosing_script_function(call)):
            candidates.append((call, head, mod))
    if not candidates:
        return []
    possible = _possible_shadowing(parsed, {head for _, head, _ in candidates})
    scopes = script_scopes(parsed)
    findings = []
    for call, head, mod in candidates:
        if head not in possible or not scopes.is_shadowed(call, head, include_imports=False):
            fix = "await a Node fs/promises API" if mod in {"fs", "node:fs"} else "await an async Node API"
            message = f"'{callee_of(call)}' blocks the event loop inside an async function; {fix}"
            findings.append(Finding(parsed.path, line_of(call), CHECK_ID, Severity.ERROR, message))
    return findings


def check_async_blocking(parsed: ParsedFile) -> list[Finding]:
    if parsed.language in SCRIPT_LANGUAGES:
        return script_blocking_findings(parsed)
    return python_blocking_findings(parsed) if parsed.language == "python" else []


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Blocking Async Calls",
    summary=(
        "Python blocking calls made directly in an async def: time.sleep, requests, synchronous httpx, urlopen, "
        "subprocess, smtplib, socket.create_connection, psycopg2.connect, synchronous AI/DB/Redis/cloud SDK "
        "constructors or calls, blocking thread primitives (threading.Lock/RLock.acquire, queue.Queue.get/put, "
        "concurrent.futures.Future.result), CPU-blocking password hashing (bcrypt.hashpw/checkpw, "
        "hashlib.pbkdf2_hmac/scrypt), and synchronous file I/O (open, pathlib Path read/write methods in non-test "
        "files). Calls offloaded to a thread are exempt. JS/TS imported Node synchronous APIs (fs, child_process, "
        "crypto, zlib) in async functions; nested synchronous callbacks are exempt."
    ),
    run=requiring(_may_block_async, check_async_blocking),
)
