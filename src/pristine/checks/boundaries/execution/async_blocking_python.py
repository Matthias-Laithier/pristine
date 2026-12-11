lazy from tree_sitter import Node

from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of, compact_str
from pristine.syntax.nodes import NESTED_SCOPE_KINDS
from pristine.syntax.parsing import ParsedFile, function_name, is_async, line_of, owned_nodes
from pristine.syntax.python_calls import EXTERNAL_CALLS, import_bindings, qualified_callee
from pristine.syntax.python_scopes import ancestors

CHECK_ID = "SAFE-7"
SYNC_HTTPX_CALLS = frozenset(
    {"httpx.get", "httpx.post", "httpx.put", "httpx.patch", "httpx.delete"}
    | {"httpx.head", "httpx.options", "httpx.request", "httpx.Client"}
)
SYNC_SDK_CALLS = frozenset(
    {"openai.OpenAI", "anthropic.Anthropic", "boto3.client", "boto3.resource", "redis.Redis"}
    | {"redis.from_url", "pymongo.MongoClient", "sqlite3.connect", "sqlalchemy.create_engine"}
    | {"qdrant_client.QdrantClient"}
)
HASH_CALLS = frozenset({"bcrypt.hashpw", "bcrypt.checkpw", "hashlib.pbkdf2_hmac", "hashlib.scrypt"})
THREAD_CLASS_CALLS = frozenset({"threading.Lock.acquire", "threading.RLock.acquire"})
BLOCKING_CALLS = (
    frozenset(EXTERNAL_CALLS)
    | SYNC_HTTPX_CALLS
    | SYNC_SDK_CALLS
    | HASH_CALLS
    | THREAD_CLASS_CALLS
    | {"time.sleep", "psycopg2.connect"}
)
BLOCKING_ROOTS = frozenset({call.partition(".")[0] for call in BLOCKING_CALLS})
PREFILTER_TOKENS = BLOCKING_ROOTS | {"open(", "pathlib", "threading", "queue", "concurrent"}
OFFLOAD_CALLS = frozenset(
    {"asyncio.to_thread", "anyio.to_thread.run_sync"}
    | {"starlette.concurrency.run_in_threadpool", "fastapi.concurrency.run_in_threadpool"}
)
OFFLOAD_SUFFIXES = (".run_in_executor", ".run_in_threadpool")
PATH_IO_METHODS = frozenset({"read_text", "read_bytes", "write_text", "write_bytes"})
LOCK_TARGETS = frozenset({"threading.Lock", "threading.RLock", "threading.Semaphore", "threading.BoundedSemaphore"})
QUEUE_TARGETS = frozenset({"queue.Queue", "queue.LifoQueue", "queue.PriorityQueue", "queue.SimpleQueue"})
FUTURE_TARGETS = frozenset({"concurrent.futures.Future", "concurrent.futures._base.Future"})
SCOPE_BREAK = frozenset({"function_definition", "lambda", "class_definition"})

type Primitives = tuple[frozenset[str], frozenset[str], frozenset[str]]
type MutablePrims = tuple[set[str], set[str], set[str]]


def may_block_python(parsed: ParsedFile) -> bool:
    text = parsed.text
    return "async" in text and "call" in parsed.nodes_by_type and any(tok in text for tok in PREFILTER_TOKENS)


def _is_offload(call: Node, bindings: dict[str, str]) -> bool:
    callee = callee_of(call)
    return (
        callee == "run_in_threadpool"
        or callee.endswith(OFFLOAD_SUFFIXES)
        or qualified_callee(callee, bindings) in OFFLOAD_CALLS
    )


def _blocking_scope(call: Node, bindings: dict[str, str]) -> Node | None:
    child = call
    for parent in ancestors(call):
        if parent.type in NESTED_SCOPE_KINDS:
            return parent if is_async(parent) and child == parent.child_by_field_name("body") else None
        if parent.type == "call" and _is_offload(parent, bindings):
            return None
        child = parent
    return None


def _classify_target(target: str, sets: MutablePrims, name: str) -> None:
    if target in LOCK_TARGETS:
        sets[0].add(name)
    elif target in QUEUE_TARGETS:
        sets[1].add(name)
    elif target in FUTURE_TARGETS:
        sets[2].add(name)


def _record_binding(
    parsed: ParsedFile,
    name: str,
    nodes: tuple[Node | None, Node | None],
    bindings: dict[str, str],
    sets: MutablePrims,
) -> None:
    type_node, rhs = nodes
    if type_node is not None:
        raw_type = compact_str(parsed.text_of(type_node) or "").partition("[")[0]
        if (resolved := qualified_callee(raw_type, bindings)) is not None:
            _classify_target(resolved, sets, name)
    if rhs is not None and rhs.type == "call":
        raw_call = compact_str(parsed.text_of(rhs.child_by_field_name("function")) or "")
        if (resolved := qualified_callee(raw_call, bindings)) is not None:
            _classify_target(resolved, sets, name)


def _param_name(parsed: ParsedFile, param: Node) -> str | None:
    name_node = param.child_by_field_name("name")
    if name_node is None and param.type == "typed_parameter":
        name_node = next((c for c in param.named_children if c.type == "identifier"), None)
    return parsed.text_of(name_node)


def _collect_primitives(parsed: ParsedFile, scope: Node, bindings: dict[str, str]) -> Primitives:
    sets: MutablePrims = (set(), set(), set())
    params = scope.child_by_field_name("parameters")
    for param in () if params is None else params.named_children:
        if (name := _param_name(parsed, param)) is not None:
            _record_binding(parsed, name, (param.child_by_field_name("type"), None), bindings, sets)
    body = scope.child_by_field_name("body") if scope.type == "function_definition" else scope
    for node in () if body is None else owned_nodes(body, SCOPE_BREAK):
        left = node.child_by_field_name("left") if node.type == "assignment" else None
        if left is not None and left.type == "identifier" and (name := parsed.text_of(left)) is not None:
            nodes = (node.child_by_field_name("type"), node.child_by_field_name("right"))
            _record_binding(parsed, name, nodes, bindings, sets)
    return frozenset(sets[0]), frozenset(sets[1]), frozenset(sets[2])


def _is_nonblocking_queue_call(parsed: ParsedFile, call: Node) -> bool:
    args = call.child_by_field_name("arguments")
    return args is not None and any(
        arg.type == "keyword_argument"
        and parsed.text_of(arg.child_by_field_name("name")) == "block"
        and parsed.text_of(arg.child_by_field_name("value")) == "False"
        for arg in args.named_children
    )


def _is_blocking_primitive(parsed: ParsedFile, call: Node, callee: str, prims: Primitives) -> bool:
    receiver, dot, method = callee.rpartition(".")
    if not dot:
        return False
    locks, queues, futures = prims
    if method == "acquire" and receiver in locks:
        return True
    if method in {"get", "put"} and receiver in queues:
        return not _is_nonblocking_queue_call(parsed, call)
    return method == "result" and receiver in futures


def _is_sync_file_io(parsed: ParsedFile, callee: str, bindings: dict[str, str], *, has_pathlib: bool) -> bool:
    if parsed.is_test or parsed.pure_path.name == "__main__.py":
        return False
    if callee == "open":
        return "open" not in bindings or bindings["open"] == "builtins.open"
    _, dot, method = callee.rpartition(".")
    return has_pathlib and bool(dot) and method in PATH_IO_METHODS


def _scope_prims(
    parsed: ParsedFile, scope: Node, bindings: dict[str, str], base: Primitives, cache: dict[Node, Primitives]
) -> Primitives:
    if (found := cache.get(scope)) is None:
        fn = _collect_primitives(parsed, scope, bindings)
        found = cache[scope] = (base[0] | fn[0], base[1] | fn[1], base[2] | fn[2])
    return found


def python_blocking_findings(parsed: ParsedFile) -> list[Finding]:
    if not any(is_async(fn) for fn in parsed.nodes_of("function_definition")):
        return []
    bindings = import_bindings(parsed)
    blocking = {name: target for name, target in bindings.items() if target.partition(".")[0] in BLOCKING_ROOTS}
    has_pathlib = any(target.partition(".")[0] == "pathlib" for target in bindings.values())
    base_prims, cache = _collect_primitives(parsed, parsed.root, bindings), {}
    findings: list[tuple[Node, Finding]] = []
    for call in parsed.nodes_of("call"):
        callee = compact_str(parsed.text_of(call.child_by_field_name("function")) or "")
        if (scope := _blocking_scope(call, bindings)) is None:
            continue
        prims = _scope_prims(parsed, scope, bindings, base_prims, cache)
        is_hit = (
            qualified_callee(callee, blocking) in BLOCKING_CALLS
            or _is_blocking_primitive(parsed, call, callee, prims)
            or _is_sync_file_io(parsed, callee, bindings, has_pathlib=has_pathlib)
        )
        if not is_hit:
            continue
        message = (
            f"'{callee}' blocks the event loop inside async function '{function_name(scope)}'; "
            "await an async API, or offload the call with asyncio.to_thread"
        )
        findings.append((call, Finding(parsed.path, line_of(call), CHECK_ID, Severity.ERROR, message)))
    findings.sort(key=lambda item: (item[1].line, -item[0].end_byte, item[0].start_byte))
    return [finding for _, finding in findings]
