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
REQUIRED_TEXT = {
    "python": ("sleep",),
    **dict.fromkeys(SCRIPT_LANGUAGES, ("setTimeout",)),
}
PYTHON_FIX = "use tenacity (@retry(...) / AsyncRetrying) instead of manual try/except sleep loops"
SCRIPT_FIX = (
    "use a dedicated retry utility with bounded attempts, backoff, and jitter instead of manual catch/setTimeout loops"
)


def _has_clause(node: Node, clause_type: str) -> bool:
    return any(child.type == clause_type for child in node.named_children)


def _has_direct_loop_try_except(loop: Node) -> bool:
    return any(
        node is not loop and node.type == "try_statement" and _has_clause(node, "except_clause")
        for node in all_nodes(loop)
    )


def _loop_has_python_sleep(loop: Node, bindings: dict[str, str]) -> bool:
    for node in all_nodes(loop):
        if node.type == "call" and qualified_callee(callee_of(node), bindings) in PYTHON_SLEEPS:
            return True
    return False


def _nested_inside_loop(node: Node, loop_types: tuple[str, ...]) -> bool:
    holder = node.parent
    while holder is not None:
        if holder.type in loop_types:
            return True
        holder = holder.parent
    return False


def _python_retries(parsed: ParsedFile) -> Iterator[Finding]:
    bindings = import_bindings(parsed)
    for loop in parsed.nodes_of(*PYTHON_LOOPS):
        if _nested_inside_loop(loop, PYTHON_LOOPS):
            continue
        if _has_direct_loop_try_except(loop) and _loop_has_python_sleep(loop, bindings):
            yield Finding(parsed.path, line_of(loop), CHECK_ID, Severity.ERROR, f"hand-rolled retry loop; {PYTHON_FIX}")


def _has_try_catch(loop: Node) -> bool:
    return any(
        node is not loop and node.type == "try_statement" and _has_clause(node, "catch_clause")
        for node in all_nodes(loop)
    )


def _loop_has_set_timeout(loop: Node) -> bool:
    for node in all_nodes(loop):
        if node.type == "call_expression" and callee_of(node) in {
            "setTimeout",
            "globalThis.setTimeout",
            "window.setTimeout",
        }:
            return True
    return False


def _script_retries(parsed: ParsedFile) -> Iterator[Finding]:
    for loop in parsed.nodes_of(*SCRIPT_LOOPS):
        if _nested_inside_loop(loop, SCRIPT_LOOPS):
            continue
        if _has_try_catch(loop) and _loop_has_set_timeout(loop):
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
        "Manual retry loops combining for/while, try/except (or try/catch), and sleep/setTimeout delays. "
        "Python code should use tenacity (@retry / AsyncRetrying); JS/TS code should use a bounded retry helper. "
        "Tests are exempt."
    ),
    run=requiring(mentions_any(REQUIRED_TEXT), check_manual_retries),
)
