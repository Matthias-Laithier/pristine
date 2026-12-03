from collections.abc import Iterator
from pathlib import PurePath

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.files.path_roles import is_test_path
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, all_nodes, line_of
from pristine.syntax.python_calls import import_bindings, qualified_callee

CHECK_ID = "SAFE-18"
PYTHON_LOOPS = ("for_statement", "while_statement")
SCRIPT_LOOPS = ("for_statement", "while_statement", "do_statement")
PYTHON_SLEEPS = frozenset({"time.sleep", "asyncio.sleep", "anyio.sleep", "trio.sleep"})
SCRIPT_SLEEPS = frozenset({"setTimeout", "globalThis.setTimeout", "window.setTimeout"})
EXIT_KINDS = frozenset({"return_statement", "break_statement"})
REQUIRED_TEXT = {
    "python": ("sleep",),
    **dict.fromkeys(SCRIPT_LANGUAGES, ("setTimeout",)),
}
PYTHON_FIX = "use tenacity (@retry(...) / AsyncRetrying) instead of manual try/except sleep loops"
SCRIPT_FIX = (
    "use a dedicated retry utility with bounded attempts, backoff, and jitter instead of manual catch/setTimeout loops"
)


def _loop_owned_nodes(loop: Node, loop_types: tuple[str, ...]) -> Iterator[Node]:
    pending = list(reversed(loop.named_children))
    while pending:
        current = pending.pop()
        if current.type in loop_types:
            continue
        yield current
        pending.extend(reversed(current.named_children))


def _has_python_sleep(root: Node, bindings: dict[str, str]) -> bool:
    return any(
        node.type == "call" and qualified_callee(callee_of(node), bindings) in PYTHON_SLEEPS for node in all_nodes(root)
    )


def _has_script_sleep(root: Node) -> bool:
    return any(node.type == "call_expression" and callee_of(node) in SCRIPT_SLEEPS for node in all_nodes(root))


def _try_exits_on_success(try_node: Node) -> bool:
    body = try_node.child_by_field_name("body")
    return body is not None and any(node.type in EXIT_KINDS for node in all_nodes(body))


def _try_is_python_retry(try_node: Node, loop: Node, bindings: dict[str, str]) -> bool:
    excepts = [child for child in try_node.named_children if child.type == "except_clause"]
    if not excepts:
        return False
    return any(_has_python_sleep(clause, bindings) for clause in excepts) or (
        _try_exits_on_success(try_node) and _has_python_sleep(loop, bindings)
    )


def _is_python_retry_loop(loop: Node, bindings: dict[str, str]) -> bool:
    return any(
        node.type == "try_statement" and _try_is_python_retry(node, loop, bindings)
        for node in _loop_owned_nodes(loop, PYTHON_LOOPS)
    )


def _try_is_script_retry(try_node: Node, loop: Node) -> bool:
    catches = [child for child in try_node.named_children if child.type == "catch_clause"]
    if not catches:
        return False
    return any(_has_script_sleep(clause) for clause in catches) or (
        _try_exits_on_success(try_node) and _has_script_sleep(loop)
    )


def _is_script_retry_loop(loop: Node) -> bool:
    return any(
        node.type == "try_statement" and _try_is_script_retry(node, loop)
        for node in _loop_owned_nodes(loop, SCRIPT_LOOPS)
    )


def _python_retries(parsed: ParsedFile) -> Iterator[Finding]:
    bindings = import_bindings(parsed)
    for loop in parsed.nodes_of(*PYTHON_LOOPS):
        if _is_python_retry_loop(loop, bindings):
            yield Finding(parsed.path, line_of(loop), CHECK_ID, Severity.ERROR, f"hand-rolled retry loop; {PYTHON_FIX}")


def _script_retries(parsed: ParsedFile) -> Iterator[Finding]:
    for loop in parsed.nodes_of(*SCRIPT_LOOPS):
        if _is_script_retry_loop(loop):
            yield Finding(parsed.path, line_of(loop), CHECK_ID, Severity.ERROR, f"hand-rolled retry loop; {SCRIPT_FIX}")


def check_manual_retries(parsed: ParsedFile) -> list[Finding]:
    if is_test_path(PurePath(parsed.path)):
        return []
    if parsed.language == "python":
        return list(_python_retries(parsed))
    if parsed.language in SCRIPT_LANGUAGES:
        return list(_script_retries(parsed))
    return []


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Hand-Rolled Retry Loops",
    summary=(
        "Manual retry loops combining for/while, try/except (or try/catch), and sleep/setTimeout backoff "
        "(either sleeping in the catch/except clause or returning/breaking on try success). "
        "Python code should use tenacity (@retry / AsyncRetrying); JS/TS should use a bounded retry helper. Tests are exempt."
    ),
    run=requiring(mentions_any(REQUIRED_TEXT), check_manual_retries),
)
