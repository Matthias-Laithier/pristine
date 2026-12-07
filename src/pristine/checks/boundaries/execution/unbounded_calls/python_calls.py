import re
from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.prefilters import heads
from pristine.reports.findings import Severity
from pristine.syntax.calls import BoundedCall, callee_of, has_unknown_argument
from pristine.syntax.parsing import ParsedFile, node_text
from pristine.syntax.python_calls import (
    EXTERNAL_CALLS,
    HTTP_METHODS,
    KEYWORD_TIMEOUT,
    import_bindings,
    keyword_values,
    positional_arguments,
    qualified_callee,
)

type Violation = tuple[Node, str, BoundedCall]

INTERACTIVE_PROGRAM = re.compile(r"\b(EDITOR|VISUAL|PAGER)\b|^[\"'](vi|vim|nvim|nano|emacs|less|more)[\"']$")
URL_SOCKET_TIMEOUT = re.compile(r"[?&]socket_timeout=")
OUTPUT_CAPTURE_KEYWORDS = frozenset({"capture_output", "stdout", "stderr"})
HTTP_METHOD_SET = frozenset(HTTP_METHODS)
HTTP_IMPORT_ROOTS = frozenset({"httpx", "requests", "aiohttp"})
HTTP_RECEIVERS = frozenset({"client", "http_client", "session", "http", "httpx", "requests", "aiohttp"})
HTTP_RECEIVER_SUFFIXES = ("_client", "_session")
HTTPX_CALLS = frozenset({*(f"httpx.{method}" for method in HTTP_METHODS), "httpx.Client", "httpx.AsyncClient"})
REDIS_URL_CALLS = frozenset(
    {"redis.from_url", "redis.Redis.from_url", "redis.asyncio.from_url", "redis.asyncio.Redis.from_url"}
)
REDIS_TIMEOUT = BoundedCall(
    "socket_timeout", None, Severity.ERROR, "pass socket_timeout=<seconds> sized to the operation's latency budget"
)
ASYNCPG_TIMEOUT = BoundedCall(
    "timeout",
    None,
    Severity.ERROR,
    "pass timeout=<seconds> or command_timeout=<seconds> sized to the operation's latency budget",
)
CLIENT_TIMEOUT_CALLS: dict[str, tuple[tuple[str, ...], BoundedCall]] = {
    "aiohttp.ClientSession": (("timeout",), KEYWORD_TIMEOUT),
    "openai.OpenAI": (("timeout",), KEYWORD_TIMEOUT),
    "openai.AsyncOpenAI": (("timeout",), KEYWORD_TIMEOUT),
    "anthropic.Anthropic": (("timeout",), KEYWORD_TIMEOUT),
    "anthropic.AsyncAnthropic": (("timeout",), KEYWORD_TIMEOUT),
    "mistralai.Mistral": (("timeout", "timeout_ms"), KEYWORD_TIMEOUT),
    "mistralai.client.Mistral": (("timeout", "timeout_ms"), KEYWORD_TIMEOUT),
    "redis.Redis": (("socket_timeout", "connection_pool"), REDIS_TIMEOUT),
    "redis.from_url": (("socket_timeout",), REDIS_TIMEOUT),
    "redis.Redis.from_url": (("socket_timeout",), REDIS_TIMEOUT),
    "redis.asyncio.Redis": (("socket_timeout", "connection_pool"), REDIS_TIMEOUT),
    "redis.asyncio.from_url": (("socket_timeout",), REDIS_TIMEOUT),
    "redis.asyncio.Redis.from_url": (("socket_timeout",), REDIS_TIMEOUT),
    "asyncpg.create_pool": (("timeout", "command_timeout"), ASYNCPG_TIMEOUT),
    "asyncpg.connect": (("timeout", "command_timeout"), ASYNCPG_TIMEOUT),
}
PYTHON_KNOWN_ROOTS = frozenset((*heads(EXTERNAL_CALLS), *heads(CLIENT_TIMEOUT_CALLS)))


def is_interactive_launch(qualified: str, arguments: list[Node]) -> bool:
    if not qualified.startswith("subprocess."):
        return False
    command = next(iter(positional_arguments(arguments)), None)
    if command is None or command.type != "list":
        return False
    program = node_text(command.named_children[0]) if command.named_children else None
    is_terminal_bound = keyword_values(arguments).keys().isdisjoint(OUTPUT_CAPTURE_KEYWORDS)
    return is_terminal_bound and INTERACTIVE_PROGRAM.search(program or "") is not None


def _is_none_node(node: Node) -> bool:
    return (node_text(node) or "").strip("() ") == "None"


def _has_external_bound(arguments: list[Node], call: BoundedCall) -> bool:
    args = [arg for arg in arguments if arg.type != "comment"]
    bound = keyword_values(args).get(call.bound)
    if bound is not None:
        return not _is_none_node(bound)
    positional = positional_arguments(args)
    if call.position is not None and len(positional) > call.position:
        return not _is_none_node(positional[call.position])
    return has_unknown_argument(args)


def _has_redis_url_timeout(qualified: str, arguments: list[Node]) -> bool:
    if qualified not in REDIS_URL_CALLS:
        return False
    positional = positional_arguments(arguments)
    url = positional[0] if positional else keyword_values(arguments).get("url")
    if url is None or url.type != "string" or any(c.type == "interpolation" for c in url.named_children):
        return False
    return URL_SOCKET_TIMEOUT.search(node_text(url) or "") is not None


def _has_any_bound(qualified: str, arguments: list[Node], bounds: tuple[str, ...]) -> bool:
    args = [arg for arg in arguments if arg.type != "comment"]
    values = keyword_values(args)
    provided = [values[name] for name in bounds if name in values]
    if provided:
        return all(not _is_none_node(value) for value in provided)
    return _has_redis_url_timeout(qualified, args) or has_unknown_argument(args)


def _is_http_receiver(callee: str) -> bool:
    receiver = callee.rsplit(".", 1)[0].rsplit(".", 1)[-1].lower()
    return receiver in HTTP_RECEIVERS or receiver.endswith(HTTP_RECEIVER_SUFFIXES)


def _has_explicit_none_timeout(callee: str, qualified: str, arguments: list[Node], *, has_http_import: bool) -> bool:
    is_httpx = qualified in HTTPX_CALLS
    is_client_method = (
        "." in callee
        and callee.rsplit(".", 1)[-1] in HTTP_METHOD_SET
        and (has_http_import or _is_http_receiver(callee))
    )
    if not (is_httpx or is_client_method):
        return False
    timeout = keyword_values(arguments).get("timeout")
    return timeout is not None and _is_none_node(timeout)


def _violation_for(
    node: Node,
    callee: str,
    qualified: str,
    arguments: list[Node],
    *,
    has_http_import: bool,
    check_none_timeout: bool,
) -> Violation | None:
    if (call := EXTERNAL_CALLS.get(qualified)) is not None:
        missing = not _has_external_bound(arguments, call) and not is_interactive_launch(qualified, arguments)
        return (node, callee, call) if missing else None
    if (client_spec := CLIENT_TIMEOUT_CALLS.get(qualified)) is not None:
        bounds, bounded_call = client_spec
        return None if _has_any_bound(qualified, arguments, bounds) else (node, callee, bounded_call)
    if (
        check_none_timeout
        and arguments
        and _has_explicit_none_timeout(callee, qualified, arguments, has_http_import=has_http_import)
    ):
        return node, callee, KEYWORD_TIMEOUT
    return None


def scan_python(parsed: ParsedFile) -> Iterator[Violation]:
    bindings = import_bindings(parsed)
    roots = {target.partition(".")[0] for target in bindings.values()}
    check_none_timeout = "timeout" in parsed.text and "None" in parsed.text
    if not check_none_timeout and roots.isdisjoint(PYTHON_KNOWN_ROOTS):
        return
    has_http_import = not roots.isdisjoint(HTTP_IMPORT_ROOTS)
    call_roots = PYTHON_KNOWN_ROOTS | {"httpx"} if check_none_timeout else PYTHON_KNOWN_ROOTS
    known_bindings = {name: target for name, target in bindings.items() if target.partition(".")[0] in call_roots}
    for node in parsed.nodes_of("call"):
        callee = callee_of(node)
        qualified = qualified_callee(callee, known_bindings) or ""
        none_candidate = check_none_timeout and (
            qualified in HTTPX_CALLS or ("." in callee and callee.rsplit(".", 1)[-1] in HTTP_METHOD_SET)
        )
        if qualified not in EXTERNAL_CALLS and qualified not in CLIENT_TIMEOUT_CALLS and not none_candidate:
            continue
        if (args := node.child_by_field_name("arguments")) is None:
            continue
        violation = _violation_for(
            node,
            callee,
            qualified,
            args.named_children,
            has_http_import=has_http_import,
            check_none_timeout=none_candidate,
        )
        if violation is not None:
            yield violation
