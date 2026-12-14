from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import requiring
from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, is_async, line_of, node_text, typed_nodes
from pristine.syntax.python_calls import import_bindings, keyword_values, positional_arguments, qualified_callee

CHECK_ID = "SAFE-23"
TENACITY_CALLS = frozenset(
    {"tenacity.retry", "tenacity.Retrying", "tenacity.AsyncRetrying", "tenacity.asyncio.AsyncRetrying"}
)
RETRY_EXC_TYPE_CALLS = frozenset({"tenacity.retry_if_exception_type", "tenacity.retry.retry_if_exception_type"})
STOP_NEVER_TARGETS = frozenset({"tenacity.stop_never", "tenacity.stop.stop_never"})
WAIT_NONE_TARGETS = frozenset({"tenacity.wait_none", "tenacity.wait.wait_none"})
BROAD_EXCEPTIONS = frozenset({"Exception", "BaseException", "builtins.Exception", "builtins.BaseException"})
JITTERLESS_WAITS = frozenset(
    {"tenacity.wait_fixed", "tenacity.wait_exponential", "tenacity.wait.wait_fixed", "tenacity.wait.wait_exponential"}
)
JITTER_WAITS = frozenset(
    {
        "tenacity.wait_random",
        "tenacity.wait_exponential_jitter",
        "tenacity.wait_random_exponential",
        "tenacity.wait.wait_random",
        "tenacity.wait.wait_exponential_jitter",
        "tenacity.wait.wait_random_exponential",
    }
)
STOP_FIX = "pass an explicit stop= policy (such as stop_after_attempt(...) or stop_after_delay(...))"
WAIT_FIX = "pass an explicit wait= backoff policy (such as wait_exponential_jitter(...))"
ASYNC_RETRYING_MSG = "use AsyncRetrying inside async def instead of blocking Retrying"
BROAD_RETRY_MSG = "do not retry bare Exception/BaseException; narrow to transient network/timeout errors"
MISSING_RETRY_MSG = (
    "pass an explicit retry= predicate (e.g. retry_if_exception_type(TimeoutError)) "
    "so non-transient bugs like ValueError/TypeError are not retried"
)
JITTER_MSG = "add jitter (wait_exponential_jitter or + wait_random) to avoid retry storms"
RERAISE_MSG = "pass reraise=True so callers receive the real exception instead of RetryError"


def _may_use_tenacity(parsed: ParsedFile) -> bool:
    return parsed.language == "python" and not parsed.is_test and "tenacity" in parsed.text


def _call_keywords(call: Node) -> tuple[dict[str, Node], bool]:
    arguments = call.child_by_field_name("arguments")
    children = [] if arguments is None else arguments.named_children
    has_splat = any(child.type == "dictionary_splat" for child in children)
    return keyword_values(children), has_splat


def _in_async_function(node: Node) -> bool:
    parent = node.parent
    while parent is not None:
        if parent.type == "function_definition":
            return is_async(parent)
        if parent.type == "lambda":
            return False
        parent = parent.parent
    return False


def _exception_names(node: Node) -> Iterator[str]:
    if node.type in {"tuple", "parenthesized_expression"}:
        for child in node.named_children:
            yield from _exception_names(child)
        return
    if (text := node_text(node)) is not None:
        yield text


def _call_retries_broad_exception(call: Node) -> bool:
    arguments = call.child_by_field_name("arguments")
    if arguments is None:
        return False
    children = [child for child in arguments.named_children if child.type != "comment"]
    if not children:
        return True
    candidates = positional_arguments(children)
    if (explicit := keyword_values(children).get("exception_types")) is not None:
        candidates = [*candidates, explicit]
    return any(name in BROAD_EXCEPTIONS for item in candidates for name in _exception_names(item))


def _has_broad_retry(retry_expr: Node, bindings: dict[str, str]) -> bool:
    return any(
        qualified_callee(callee_of(call), bindings) in RETRY_EXC_TYPE_CALLS and _call_retries_broad_exception(call)
        for call in typed_nodes(retry_expr, "call")
    )


def _is_stop_never(stop_expr: Node, bindings: dict[str, str]) -> bool:
    raw = callee_of(stop_expr) if stop_expr.type == "call" else (node_text(stop_expr) or "")
    return qualified_callee(raw, bindings) in STOP_NEVER_TARGETS


def _is_wait_none(wait_expr: Node, bindings: dict[str, str]) -> bool:
    called = {qualified_callee(callee_of(call), bindings) for call in typed_nodes(wait_expr, "call")}
    if called:
        return called <= WAIT_NONE_TARGETS
    return qualified_callee(node_text(wait_expr) or "", bindings) in WAIT_NONE_TARGETS


def _is_jitterless_wait(wait_expr: Node, bindings: dict[str, str]) -> bool:
    called = {qualified_callee(callee_of(call), bindings) for call in typed_nodes(wait_expr, "call")}
    return bool(called & JITTERLESS_WAITS) and not (called & JITTER_WAITS)


def _missing_reraise(keywords: dict[str, Node]) -> bool:
    callback = keywords.get("retry_error_callback")
    if callback is not None and (node_text(callback) or "").strip("() ") != "None":
        return False
    reraise = keywords.get("reraise")
    return reraise is None or (node_text(reraise) or "").strip("() ") == "False"


def _explicit_arg_findings(
    parsed: ParsedFile, call: Node, qualified: str, keywords: dict[str, Node], bindings: dict[str, str]
) -> Iterator[Finding]:
    if (retry_expr := keywords.get("retry")) is not None and _has_broad_retry(retry_expr, bindings):
        yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.ERROR, BROAD_RETRY_MSG)
    if (stop_expr := keywords.get("stop")) is not None and _is_stop_never(stop_expr, bindings):
        message = f"'{qualified}()' uses 'stop=stop_never' and can retry forever; {STOP_FIX}"
        yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.ERROR, message)
    if (wait_expr := keywords.get("wait")) is not None and _is_wait_none(wait_expr, bindings):
        message = f"'{qualified}()' uses 'wait=wait_none()' with no backoff; {WAIT_FIX}"
        yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.ERROR, message)
    elif wait_expr is not None and _is_jitterless_wait(wait_expr, bindings):
        yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.WARNING, JITTER_MSG)


def _call_findings(parsed: ParsedFile, call: Node, bindings: dict[str, str]) -> Iterator[Finding]:
    qualified = qualified_callee(callee_of(call), bindings)
    if qualified not in TENACITY_CALLS:
        return
    if qualified == "tenacity.Retrying" and _in_async_function(call):
        yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.ERROR, ASYNC_RETRYING_MSG)
    keywords, has_splat = _call_keywords(call)
    yield from _explicit_arg_findings(parsed, call, qualified, keywords, bindings)
    if has_splat:
        return
    if "stop" not in keywords:
        message = f"'{qualified}()' has no 'stop=' bound and can retry forever; {STOP_FIX}"
        yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.ERROR, message)
    if "wait" not in keywords:
        message = f"'{qualified}()' has no 'wait=' backoff and can cause retry storms; {WAIT_FIX}"
        yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.ERROR, message)
    if "retry" not in keywords:
        yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.WARNING, MISSING_RETRY_MSG)
    if _missing_reraise(keywords):
        yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.WARNING, RERAISE_MSG)


def _bare_decorator_findings(parsed: ParsedFile, bindings: dict[str, str]) -> Iterator[Finding]:
    for decorator in parsed.nodes_of("decorator"):
        expr = decorator.named_children[0] if decorator.named_children else None
        if expr is None or expr.type == "call":
            continue
        if qualified_callee(parsed.text_of(expr) or "", bindings) == "tenacity.retry":
            message = f"bare '@{parsed.text_of(expr)}' has no 'stop=' or 'wait=' policy; {STOP_FIX} and {WAIT_FIX}"
            yield Finding(parsed.path, line_of(decorator), CHECK_ID, Severity.ERROR, message)


def check_tenacity_bounds(parsed: ParsedFile) -> list[Finding]:
    if parsed.language != "python" or parsed.is_test:
        return []
    bindings = import_bindings(parsed)
    if not any(target == "tenacity" or target.startswith("tenacity.") for target in bindings.values()):
        return []
    findings = list(_bare_decorator_findings(parsed, bindings)) if "decorator" in parsed.nodes_by_type else []
    for call in parsed.nodes_of("call"):
        findings.extend(_call_findings(parsed, call, bindings))
    return findings


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Bounded Tenacity Retries",
    summary=(
        "Python tenacity.retry, Retrying, and AsyncRetrying calls (or bare @retry decorators) missing stop=, wait=, "
        "or reraise=True (without retry_error_callback), using sync Retrying inside async def, retrying bare "
        "Exception/BaseException, or using jitterless wait_fixed/wait_exponential. Calls unpacking **kwargs are exempt "
        "from missing-argument checks; tests are exempt."
    ),
    run=requiring(_may_use_tenacity, check_tenacity_bounds),
)
