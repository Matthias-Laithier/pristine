import ast
from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of, has_unknown_argument
from pristine.syntax.parsing import ParsedFile, is_async, line_of
from pristine.syntax.python_calls import import_bindings, keyword_values, positional_arguments, qualified_callee
from pristine.syntax.python_scopes import is_method, parameter_names

CHECK_ID = "SAFE-29"
CACHE_DECORATORS = frozenset({"functools.cache", "functools.lru_cache"})
CACHE_BINDING_TARGETS = frozenset({"functools"}) | CACHE_DECORATORS
CLASSMETHOD_DECORATORS = frozenset({"classmethod", "builtins.classmethod"})
STATIC_OR_CLASS_DECORATORS = frozenset({"staticmethod", "builtins.staticmethod"}) | CLASSMETHOD_DECORATORS
NON_PARAM_KINDS = frozenset({"positional_separator", "keyword_separator", "comment"})
QUEUE_FACTORIES = frozenset({"asyncio.Queue", "queue.Queue", "queue.LifoQueue", "queue.PriorityQueue"})
QUEUE_BINDING_TARGETS = frozenset({"asyncio", "queue"}) | QUEUE_FACTORIES
ASYNC_CACHE_MESSAGE = "@lru_cache/@cache on async def caches the single-use coroutine and crashes on the second call"
METHOD_CACHE_MESSAGE = "@lru_cache/@cache on an instance method pins self in memory forever"
UNBOUNDED_CACHE_MESSAGE = (
    "unbounded cache on parameterized function can OOM; pass an explicit maxsize= or use a bounded TTL cache"
)
UNBOUNDED_QUEUE_MESSAGE = "unbounded queue has no backpressure and can OOM; pass a positive maxsize="
REDIS_KEYS_MESSAGE = "Redis .keys() blocks the single-threaded server in production; use .scan_iter() instead"


def _call_args(call: Node) -> list[Node]:
    arguments = call.child_by_field_name("arguments")
    return [] if arguments is None else [child for child in arguments.named_children if child.type != "comment"]


def _decorator_target(parsed: ParsedFile, decorator: Node) -> tuple[Node | None, str]:
    expr = decorator.named_children[0] if decorator.named_children else None
    if expr is None:
        return None, ""
    return expr, callee_of(expr) if expr.type == "call" else (parsed.text_of(expr) or "")


def _maxsize_arg(children: list[Node]) -> Node | None:
    maxsize = keyword_values(children).get("maxsize")
    if maxsize is None:
        positional = positional_arguments(children)
        maxsize = positional[0] if positional else None
    while maxsize is not None and maxsize.type == "parenthesized_expression":
        maxsize = maxsize.named_children[0] if maxsize.named_children else None
    return maxsize


def _literal_number(parsed: ParsedFile, node: Node) -> int | float | None:
    text = (parsed.text_of(node) or "").strip()
    if not text:
        return None
    try:
        value = ast.literal_eval(text)
    except SyntaxError, ValueError:
        return None
    return int(value) if isinstance(value, bool) else (value if isinstance(value, (int, float)) else None)


def _has_decorator(parsed: ParsedFile, decorated: Node, names: frozenset[str]) -> bool:
    return any(_decorator_target(parsed, c)[1] in names for c in decorated.named_children if c.type == "decorator")


def _parameter_count(parsed: ParsedFile, decorated: Node, function: Node) -> int:
    params = function.child_by_field_name("parameters")
    if params is None:
        return 0
    count = sum(1 for c in params.named_children if c.type not in NON_PARAM_KINDS)
    return max(0, count - 1) if _has_decorator(parsed, decorated, CLASSMETHOD_DECORATORS) else count


def _cache_violation(parsed: ParsedFile, decorated: Node, fn: Node, expr: Node, qualified: str) -> str | None:
    if is_async(fn):
        return ASYNC_CACHE_MESSAGE
    maxsize = _maxsize_arg(_call_args(expr)) if expr.type == "call" else None
    is_inst = (
        is_method(fn)
        and not _has_decorator(parsed, decorated, STATIC_OR_CLASS_DECORATORS)
        and bool(names := parameter_names(fn))
        and names[0] == "self"
    )
    if is_inst and not (
        qualified == "functools.lru_cache" and maxsize is not None and _literal_number(parsed, maxsize) == 0
    ):
        return METHOD_CACHE_MESSAGE
    unbounded = qualified == "functools.cache" or (maxsize is not None and parsed.text_of(maxsize) == "None")
    return UNBOUNDED_CACHE_MESSAGE if unbounded and _parameter_count(parsed, decorated, fn) >= 1 else None


def _function_cache_findings(
    parsed: ParsedFile, decorated: Node, fn: Node, bindings: dict[str, str], heads: set[str]
) -> Iterator[Finding]:
    for child in decorated.named_children:
        if child.type != "decorator":
            continue
        expr, raw = _decorator_target(parsed, child)
        if expr is None or raw.partition(".")[0] not in heads:
            continue
        qualified = qualified_callee(raw, bindings)
        if (
            qualified in CACHE_DECORATORS
            and (msg := _cache_violation(parsed, decorated, fn, expr, qualified)) is not None
        ):
            yield Finding(parsed.path, line_of(child), CHECK_ID, Severity.ERROR, msg)


def _call_base_callee(parsed: ParsedFile, call: Node) -> str:
    func = call.child_by_field_name("function")
    if func is not None and func.type == "subscript":
        func = func.child_by_field_name("value")
    text = parsed.text_of(func) or ""
    return "".join(text.split()) if (" " in text or "\n" in text or "\t" in text) else text


def _is_unbounded_queue_args(parsed: ParsedFile, arguments: list[Node]) -> bool:
    if has_unknown_argument(arguments):
        return False
    maxsize = _maxsize_arg(arguments)
    if maxsize is None:
        return True
    value = _literal_number(parsed, maxsize)
    return value is not None and value <= 0


def _queue_findings(
    parsed: ParsedFile, calls: list[Node], bindings: dict[str, str], heads: set[str]
) -> Iterator[Finding]:
    for call in calls:
        raw = _call_base_callee(parsed, call)
        if raw.partition(".")[0] not in heads:
            continue
        if qualified_callee(raw, bindings) in QUEUE_FACTORIES and _is_unbounded_queue_args(parsed, _call_args(call)):
            yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.ERROR, UNBOUNDED_QUEUE_MESSAGE)


def _redis_keys_findings(parsed: ParsedFile, bindings: dict[str, str]) -> Iterator[Finding]:
    if parsed.is_test or ".keys(" not in parsed.text:
        return
    has_redis_import = any(v == "redis" or v.startswith("redis.") for v in bindings.values())
    for call in parsed.nodes_of("call"):
        callee = _call_base_callee(parsed, call)
        if not callee.endswith(".keys") or not _call_args(call):
            continue
        recv = callee.removesuffix(".keys").lower()
        if has_redis_import or "redis" in recv:
            yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.ERROR, REDIS_KEYS_MESSAGE)


def check_cache_and_queues(parsed: ParsedFile) -> list[Finding]:
    if parsed.language != "python":
        return []
    text = parsed.text
    decorated = parsed.nodes_of("decorated_definition") if "cache" in text else []
    calls = parsed.nodes_of("call") if not parsed.is_test and "Queue" in text else []
    has_keys = not parsed.is_test and ".keys(" in text
    if not decorated and not calls and not has_keys:
        return []
    bindings = import_bindings(parsed)
    findings: list[Finding] = []
    if decorated and (cache_heads := {k for k, v in bindings.items() if v in CACHE_BINDING_TARGETS}):
        findings.extend(
            f
            for dec in decorated
            if (fn := dec.child_by_field_name("definition")) is not None and fn.type == "function_definition"
            for f in _function_cache_findings(parsed, dec, fn, bindings, cache_heads)
        )
    if calls and (queue_heads := {k for k, v in bindings.items() if v in QUEUE_BINDING_TARGETS}):
        findings.extend(_queue_findings(parsed, calls, bindings, queue_heads))
    if has_keys:
        findings.extend(_redis_keys_findings(parsed, bindings))
    return sorted(findings, key=lambda finding: finding.line) if len(findings) > 1 else findings


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Cache Bounds and Queue Backpressure",
    summary=(
        "Flags Python @functools.cache/@lru_cache on async def or instance methods, unbounded @cache or "
        "@lru_cache(maxsize=None) on parameterized functions (zero-argument caches are allowed), and "
        "unbounded asyncio.Queue / queue.*Queue instances missing a positive maxsize= outside tests."
    ),
    run=check_cache_and_queues,
)
