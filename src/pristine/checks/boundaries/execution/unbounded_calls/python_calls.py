import re
from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.execution.unbounded_calls.calls import Violation
from pristine.checks.prefilters import heads
from pristine.reports.findings import Severity
from pristine.syntax.calls import BoundedCall, calls_of, has_unknown_argument
from pristine.syntax.parsing import ParsedFile, node_text
from pristine.syntax.python_calls import (
    EXTERNAL_CALLS,
    HTTP_METHODS,
    KEYWORD_TIMEOUT,
    has_bound,
    import_bindings,
    keyword_values,
    positional_arguments,
    qualified_callee,
)

INTERACTIVE_PROGRAM = re.compile(r"\b(EDITOR|VISUAL|PAGER)\b|^[\"'](vi|vim|nvim|nano|emacs|less|more)[\"']$")
OUTPUT_CAPTURE_KEYWORDS = frozenset({"capture_output", "stdout", "stderr"})
HTTP_METHOD_SET = frozenset(HTTP_METHODS)
HTTPX_CALLS = frozenset({*(f"httpx.{method}" for method in HTTP_METHODS), "httpx.Client", "httpx.AsyncClient"})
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
    "redis.Redis": (("socket_timeout",), REDIS_TIMEOUT),
    "redis.from_url": (("socket_timeout",), REDIS_TIMEOUT),
    "redis.Redis.from_url": (("socket_timeout",), REDIS_TIMEOUT),
    "redis.asyncio.Redis": (("socket_timeout",), REDIS_TIMEOUT),
    "redis.asyncio.from_url": (("socket_timeout",), REDIS_TIMEOUT),
    "redis.asyncio.Redis.from_url": (("socket_timeout",), REDIS_TIMEOUT),
    "asyncpg.create_pool": (("timeout", "command_timeout"), ASYNCPG_TIMEOUT),
    "asyncpg.connect": (("timeout", "command_timeout"), ASYNCPG_TIMEOUT),
}
PYTHON_REQUIRED_TEXT = (*heads(EXTERNAL_CALLS), *heads(CLIENT_TIMEOUT_CALLS), "timeout")


def is_interactive_launch(qualified: str, arguments: list[Node]) -> bool:
    command = next(iter(positional_arguments(arguments)), None)
    if not qualified.startswith("subprocess.") or command is None or command.type != "list":
        return False
    program = node_text(command.named_children[0]) if command.named_children else None
    is_terminal_bound = keyword_values(arguments).keys().isdisjoint(OUTPUT_CAPTURE_KEYWORDS)
    return is_terminal_bound and INTERACTIVE_PROGRAM.search(program or "") is not None


def _has_any_bound(arguments: list[Node], bounds: tuple[str, ...]) -> bool:
    values = keyword_values(arguments)
    provided = [values[name] for name in bounds if name in values]
    if provided:
        return all(node_text(value) != "None" for value in provided)
    return has_unknown_argument(arguments)


def _has_explicit_none_timeout(callee: str, qualified: str, arguments: list[Node]) -> bool:
    is_httpx = qualified in HTTPX_CALLS
    is_client_method = "." in callee and callee.rsplit(".", 1)[-1] in HTTP_METHOD_SET
    if not (is_httpx or is_client_method):
        return False
    timeout = keyword_values(arguments).get("timeout")
    return timeout is not None and node_text(timeout) == "None"


def _violation_for(node: Node, callee: str, qualified: str, arguments: list[Node]) -> Violation | None:
    if (call := EXTERNAL_CALLS.get(qualified)) is not None:
        missing = not has_bound(arguments, call) and not is_interactive_launch(qualified, arguments)
        return Violation(node, callee, call) if missing else None
    if (client_spec := CLIENT_TIMEOUT_CALLS.get(qualified)) is not None:
        bounds, bounded_call = client_spec
        return None if _has_any_bound(arguments, bounds) else Violation(node, callee, bounded_call)
    if _has_explicit_none_timeout(callee, qualified, arguments):
        return Violation(node, callee, KEYWORD_TIMEOUT)
    return None


def scan_python(parsed: ParsedFile) -> Iterator[Violation]:
    bindings = import_bindings(parsed)
    for node, callee, arguments in calls_of(parsed, "call"):
        qualified = qualified_callee(callee, bindings) or ""
        if (violation := _violation_for(node, callee, qualified, arguments)) is not None:
            yield violation
