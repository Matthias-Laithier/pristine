from collections.abc import Iterator
from pathlib import PurePath

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.files.path_roles import is_test_path
from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of, node_text
from pristine.syntax.python_calls import import_bindings, qualified_callee

CHECK_ID = "SAFE-23"
TENACITY_CALLS = frozenset(
    {"tenacity.retry", "tenacity.Retrying", "tenacity.AsyncRetrying", "tenacity.asyncio.AsyncRetrying"}
)
REQUIRED_TEXT = {"python": ("tenacity",)}
STOP_FIX = "pass an explicit stop= policy (such as stop_after_attempt(...) or stop_after_delay(...))"
WAIT_FIX = "pass an explicit wait= backoff policy (such as wait_exponential_jitter(...))"


def _call_keywords(call: Node) -> tuple[set[str], bool]:
    arguments = call.child_by_field_name("arguments")
    children = [] if arguments is None else arguments.named_children
    has_splat = any(child.type == "dictionary_splat" for child in children)
    names = {
        name
        for child in children
        if child.type == "keyword_argument" and (name := node_text(child.child_by_field_name("name"))) is not None
    }
    return names, has_splat


def _call_findings(parsed: ParsedFile, call: Node, bindings: dict[str, str]) -> Iterator[Finding]:
    qualified = qualified_callee(callee_of(call), bindings)
    if qualified not in TENACITY_CALLS:
        return
    keywords, has_splat = _call_keywords(call)
    if has_splat:
        return
    if "stop" not in keywords:
        message = f"'{qualified}()' has no 'stop=' bound and can retry forever; {STOP_FIX}"
        yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.ERROR, message)
    if "wait" not in keywords:
        message = f"'{qualified}()' has no 'wait=' backoff and can cause retry storms; {WAIT_FIX}"
        yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.ERROR, message)


def _bare_decorator_findings(parsed: ParsedFile, bindings: dict[str, str]) -> Iterator[Finding]:
    for decorator in parsed.nodes_of("decorator"):
        expr = decorator.named_children[0] if decorator.named_children else None
        if expr is None or expr.type == "call":
            continue
        qualified = qualified_callee(node_text(expr) or "", bindings)
        if qualified == "tenacity.retry":
            message = f"bare '@{node_text(expr)}' has no 'stop=' or 'wait=' policy; {STOP_FIX} and {WAIT_FIX}"
            yield Finding(parsed.path, line_of(decorator), CHECK_ID, Severity.ERROR, message)


def check_tenacity_bounds(parsed: ParsedFile) -> list[Finding]:
    if parsed.language != "python" or is_test_path(PurePath(parsed.path)):
        return []
    bindings = import_bindings(parsed)
    findings = list(_bare_decorator_findings(parsed, bindings))
    for call in parsed.nodes_of("call"):
        findings.extend(_call_findings(parsed, call, bindings))
    return findings


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Bounded Tenacity Retries",
    summary=(
        "Python tenacity.retry, Retrying, and AsyncRetrying calls (or bare @retry decorators) missing an explicit "
        "stop= bound or wait= backoff policy. Calls unpacking **kwargs and tests are exempt."
    ),
    run=requiring(mentions_any(REQUIRED_TEXT), check_tenacity_bounds),
)
