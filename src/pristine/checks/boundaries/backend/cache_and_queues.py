import ast
from collections.abc import Iterator
from pathlib import PurePath

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.files.path_roles import is_test_path
from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of, has_unknown_argument
from pristine.syntax.parsing import ParsedFile, is_async, line_of, node_text
from pristine.syntax.python_calls import import_bindings, keyword_values, positional_arguments, qualified_callee
from pristine.syntax.python_scopes import is_method, parameter_names

CHECK_ID = "SAFE-29"
REQUIRED_TEXT = {"python": ("cache", "Queue")}
CACHE_DECORATORS = frozenset({"functools.cache", "functools.lru_cache"})
STATIC_OR_CLASS_DECORATORS = frozenset({"staticmethod", "classmethod", "builtins.staticmethod", "builtins.classmethod"})
NON_PARAM_KINDS = frozenset({"positional_separator", "keyword_separator", "comment"})
QUEUE_FACTORIES = frozenset({"asyncio.Queue", "queue.Queue", "queue.LifoQueue", "queue.PriorityQueue"})
ASYNC_CACHE_MESSAGE = "@lru_cache/@cache on async def caches the single-use coroutine and crashes on the second call"
METHOD_CACHE_MESSAGE = "@lru_cache/@cache on an instance method pins self in memory forever"
UNBOUNDED_CACHE_MESSAGE = (
    "unbounded cache on parameterized function can OOM; pass an explicit maxsize= or use a bounded TTL cache"
)
UNBOUNDED_QUEUE_MESSAGE = "unbounded queue has no backpressure and can OOM; pass a positive maxsize="


def _decorator_target(decorator: Node) -> tuple[Node | None, str]:
    expr = decorator.named_children[0] if decorator.named_children else None
    if expr is None:
        return None, ""
    raw = callee_of(expr) if expr.type == "call" else (node_text(expr) or "")
    return expr, raw


def _is_unbounded_cache(expr: Node, qualified: str) -> bool:
    if qualified == "functools.cache":
        return True
    if expr.type != "call":
        return False
    arguments = expr.child_by_field_name("arguments")
    children = [] if arguments is None else arguments.named_children
    maxsize = keyword_values(children).get("maxsize")
    if maxsize is not None:
        return node_text(maxsize) == "None"
    positional = positional_arguments(children)
    return bool(positional) and node_text(positional[0]) == "None"


def _has_static_or_class_decorator(decorated: Node) -> bool:
    for child in decorated.named_children:
        if child.type != "decorator":
            continue
        _, raw = _decorator_target(child)
        if raw in STATIC_OR_CLASS_DECORATORS:
            return True
    return False


def _is_instance_method(decorated: Node, function: Node) -> bool:
    if not is_method(function) or _has_static_or_class_decorator(decorated):
        return False
    names = parameter_names(function)
    return bool(names) and names[0] == "self"


def _parameter_count(function: Node) -> int:
    params = function.child_by_field_name("parameters")
    if params is None:
        return 0
    return sum(1 for child in params.named_children if child.type not in NON_PARAM_KINDS)


def _cache_violation_message(decorated: Node, function: Node, expr: Node, qualified: str) -> str | None:
    if is_async(function):
        return ASYNC_CACHE_MESSAGE
    if _is_instance_method(decorated, function):
        return METHOD_CACHE_MESSAGE
    if _is_unbounded_cache(expr, qualified) and _parameter_count(function) >= 1:
        return UNBOUNDED_CACHE_MESSAGE
    return None


def _function_cache_findings(path: str, decorated: Node, function: Node, bindings: dict[str, str]) -> Iterator[Finding]:
    for child in decorated.named_children:
        if child.type != "decorator":
            continue
        expr, raw = _decorator_target(child)
        qualified = qualified_callee(raw, bindings)
        if expr is None or qualified not in CACHE_DECORATORS:
            continue
        message = _cache_violation_message(decorated, function, expr, qualified)
        if message is not None:
            yield Finding(path, line_of(child), CHECK_ID, Severity.ERROR, message)


def _cache_findings(parsed: ParsedFile, bindings: dict[str, str]) -> Iterator[Finding]:
    for decorated in parsed.nodes_of("decorated_definition"):
        definition = decorated.child_by_field_name("definition")
        if definition is None or definition.type != "function_definition":
            continue
        yield from _function_cache_findings(parsed.path, decorated, definition, bindings)


def _call_base_callee(call: Node) -> str:
    func = call.child_by_field_name("function")
    if func is not None and func.type == "subscript":
        func = func.child_by_field_name("value")
    return "".join((node_text(func) or "").split())


def _literal_number(node: Node) -> int | float | None:
    text = (node_text(node) or "").strip()
    if not text:
        return None
    try:
        value = ast.literal_eval(text)
    except SyntaxError, ValueError:
        return None
    return value if isinstance(value, (int, float)) and not isinstance(value, bool) else None


def _is_unbounded_queue_args(arguments: list[Node]) -> bool:
    if has_unknown_argument(arguments):
        return False
    maxsize = keyword_values(arguments).get("maxsize")
    if maxsize is None:
        positional = positional_arguments(arguments)
        maxsize = positional[0] if positional else None
    if maxsize is None:
        return True
    value = _literal_number(maxsize)
    return value is not None and value <= 0


def _queue_findings(parsed: ParsedFile, bindings: dict[str, str]) -> Iterator[Finding]:
    for call in parsed.nodes_of("call"):
        qualified = qualified_callee(_call_base_callee(call), bindings)
        if qualified not in QUEUE_FACTORIES:
            continue
        arguments = call.child_by_field_name("arguments")
        children = [] if arguments is None else arguments.named_children
        if _is_unbounded_queue_args(children):
            yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.ERROR, UNBOUNDED_QUEUE_MESSAGE)


def check_cache_and_queues(parsed: ParsedFile) -> list[Finding]:
    if parsed.language != "python":
        return []
    bindings = import_bindings(parsed)
    findings = list(_cache_findings(parsed, bindings))
    if not is_test_path(PurePath(parsed.path)):
        findings.extend(_queue_findings(parsed, bindings))
    return sorted(findings, key=lambda finding: finding.line)


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Cache Bounds and Queue Backpressure",
    summary=(
        "Flags Python @functools.cache/@lru_cache on async def or instance methods, unbounded @cache or "
        "@lru_cache(maxsize=None) on parameterized functions (zero-argument caches are allowed), and "
        "unbounded asyncio.Queue / queue.*Queue instances missing a positive maxsize= outside tests."
    ),
    run=requiring(mentions_any(REQUIRED_TEXT), check_cache_and_queues),
)
