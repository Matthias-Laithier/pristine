from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import requiring
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.calls import callee_of
from pristine.syntax.nodes import FUNCTION_KINDS
from pristine.syntax.parsing import ParsedFile, line_of, node_text, owned_nodes
from pristine.syntax.python_calls import import_bindings, qualified_callee

CHECK_ID = "SAFE-18"
PYTHON_LOOPS = ("for_statement", "while_statement")
SCRIPT_LOOPS = ("for_statement", "for_in_statement", "while_statement", "do_statement")
PYTHON_SCOPE_STOPS = frozenset({"function_definition", "lambda", "class_definition"})
SCRIPT_SCOPE_STOPS = FUNCTION_KINDS | {"generator_function", "class_declaration", "abstract_class_declaration", "class"}
PYTHON_LOOP_STOPS = PYTHON_SCOPE_STOPS | frozenset(PYTHON_LOOPS)
SCRIPT_LOOP_STOPS = SCRIPT_SCOPE_STOPS | frozenset(SCRIPT_LOOPS)
PYTHON_SLEEPS = frozenset({"time.sleep", "asyncio.sleep", "anyio.sleep", "trio.sleep"})
PYTHON_SLEEP_ROOTS = frozenset({"time", "asyncio", "anyio", "trio"})
SCRIPT_SLEEPS = frozenset({"setTimeout", "globalThis.setTimeout", "window.setTimeout"})
EXIT_KINDS = frozenset({"return_statement", "break_statement"})
PYTHON_FIX = "use tenacity (@retry(...) / AsyncRetrying) instead of manual try/except sleep loops"
SCRIPT_FIX = (
    "use a dedicated retry utility with bounded attempts, backoff, and jitter instead of manual catch/setTimeout loops"
)


def _may_retry_manually(parsed: ParsedFile) -> bool:
    if parsed.is_test:
        return False
    text = parsed.text
    if parsed.language == "python":
        return "sleep" in text and "except" in text and "try_statement" in parsed.nodes_by_type
    return (
        parsed.language in SCRIPT_LANGUAGES
        and "setTimeout" in text
        and "catch" in text
        and "try_statement" in parsed.nodes_by_type
    )


def _is_promise_executor(node: Node) -> bool:
    if node.type not in {"arrow_function", "function_expression"}:
        return False
    args = node.parent
    new_expr = args.parent if args is not None and args.type == "arguments" else None
    return (
        new_expr is not None
        and new_expr.type == "new_expression"
        and node_text(new_expr.child_by_field_name("constructor")) == "Promise"
    )


def _has_python_sleep(root: Node, bindings: dict[str, str], stop_kinds: frozenset[str] = PYTHON_SCOPE_STOPS) -> bool:
    return any(
        node.type == "call" and qualified_callee(callee_of(node), bindings) in PYTHON_SLEEPS
        for node in owned_nodes(root, stop_kinds)
    )


def _has_script_sleep(root: Node, stop_kinds: frozenset[str] = SCRIPT_SCOPE_STOPS) -> bool:
    pending = list(reversed(root.named_children))
    while pending:
        current = pending.pop()
        if current.type in stop_kinds and not _is_promise_executor(current):
            continue
        if current.type == "call_expression" and callee_of(current) in SCRIPT_SLEEPS:
            return True
        pending.extend(reversed(current.named_children))
    return False


def _try_exits_on_success(try_node: Node, stop_kinds: frozenset[str]) -> bool:
    body = try_node.child_by_field_name("body")
    return body is not None and any(node.type in EXIT_KINDS for node in owned_nodes(body, stop_kinds))


def _try_is_python_retry(try_node: Node, *, loop_has_sleep: bool, bindings: dict[str, str]) -> bool:
    excepts = [child for child in try_node.named_children if child.type == "except_clause"]
    if not excepts:
        return False
    return any(_has_python_sleep(clause, bindings) for clause in excepts) or (
        loop_has_sleep and _try_exits_on_success(try_node, PYTHON_SCOPE_STOPS)
    )


def _is_python_retry_loop(loop: Node, bindings: dict[str, str]) -> bool:
    owned = list(owned_nodes(loop, PYTHON_LOOP_STOPS))
    tries = [node for node in owned if node.type == "try_statement"]
    if not tries:
        return False
    loop_has_sleep = any(
        node.type == "call" and qualified_callee(callee_of(node), bindings) in PYTHON_SLEEPS for node in owned
    )
    return any(_try_is_python_retry(node, loop_has_sleep=loop_has_sleep, bindings=bindings) for node in tries)


def _try_is_script_retry(try_node: Node, *, loop_has_sleep: bool) -> bool:
    catches = [child for child in try_node.named_children if child.type == "catch_clause"]
    if not catches:
        return False
    return any(_has_script_sleep(clause) for clause in catches) or (
        loop_has_sleep and _try_exits_on_success(try_node, SCRIPT_SCOPE_STOPS)
    )


def _is_script_retry_loop(loop: Node) -> bool:
    tries = [node for node in owned_nodes(loop, SCRIPT_LOOP_STOPS) if node.type == "try_statement"]
    if not tries:
        return False
    loop_has_sleep = _has_script_sleep(loop, SCRIPT_LOOP_STOPS)
    return any(_try_is_script_retry(node, loop_has_sleep=loop_has_sleep) for node in tries)


def _python_retries(parsed: ParsedFile) -> Iterator[Finding]:
    bindings = import_bindings(parsed)
    if not any(target.partition(".")[0] in PYTHON_SLEEP_ROOTS for target in bindings.values()):
        return
    for loop in parsed.nodes_of(*PYTHON_LOOPS):
        if _is_python_retry_loop(loop, bindings):
            yield Finding(parsed.path, line_of(loop), CHECK_ID, Severity.ERROR, f"hand-rolled retry loop; {PYTHON_FIX}")


def _script_retries(parsed: ParsedFile) -> Iterator[Finding]:
    for loop in parsed.nodes_of(*SCRIPT_LOOPS):
        if _is_script_retry_loop(loop):
            yield Finding(parsed.path, line_of(loop), CHECK_ID, Severity.ERROR, f"hand-rolled retry loop; {SCRIPT_FIX}")


def check_manual_retries(parsed: ParsedFile) -> list[Finding]:
    if parsed.is_test:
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
    run=requiring(_may_retry_manually, check_manual_retries),
)
