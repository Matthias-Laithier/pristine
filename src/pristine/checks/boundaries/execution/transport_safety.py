from collections.abc import Iterator
from pathlib import PurePath

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.files.path_roles import is_test_path
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, all_nodes, line_of, node_text
from pristine.syntax.python_calls import import_bindings, qualified_callee

CHECK_ID = "SAFE-19"
MANAGED_CLIENTS = frozenset({"httpx.Client", "httpx.AsyncClient", "aiohttp.ClientSession"})
CLOSE_METHODS = frozenset({"close", "aclose"})
TLS_KEYWORDS = frozenset({"verify", "ssl"})
REQUIRED_TEXT = {
    "python": ("verify", "ssl", "Client", "ClientSession"),
    **dict.fromkeys(SCRIPT_LANGUAGES, ("rejectUnauthorized",)),
}
TLS_FIX = "keep TLS certificate verification enabled and configure trusted CA certificates instead"
CLIENT_FIX = "open HTTP clients with 'with' / 'async with' or inject a shared client from the composition root"


def _is_attribute_assignment(node: Node) -> bool:
    left = node.child_by_field_name("left") if node.type == "assignment" else None
    return left is not None and left.type == "attribute"


def _in_context_or_return(node: Node) -> bool:
    holder = node.parent
    while holder is not None and holder.type != "function_definition":
        if holder.type in {"with_item", "with_statement", "return_statement"} or _is_attribute_assignment(holder):
            return True
        holder = holder.parent
    return False


def _assigned_local_name(call: Node) -> str | None:
    parent = call.parent
    if parent is None or parent.type != "assignment":
        return None
    left = parent.child_by_field_name("left")
    return node_text(left) if left is not None and left.type == "identifier" else None


def _is_closed_in_function(function: Node, name: str) -> bool:
    close_calls = {f"{name}.{method}" for method in CLOSE_METHODS}
    return any(node.type == "call" and callee_of(node) in close_calls for node in all_nodes(function))


def _python_tls_findings(parsed: ParsedFile) -> Iterator[Finding]:
    for keyword in parsed.nodes_of("keyword_argument"):
        name = node_text(keyword.child_by_field_name("name"))
        value = keyword.child_by_field_name("value")
        if name in TLS_KEYWORDS and value is not None and value.type == "false":
            message = f"disables TLS certificate verification ('{name}=False'); {TLS_FIX}"
            yield Finding(parsed.path, line_of(keyword), CHECK_ID, Severity.ERROR, message)


def _function_client_findings(parsed: ParsedFile, function: Node, bindings: dict[str, str]) -> Iterator[Finding]:
    for node in all_nodes(function):
        if node.type != "call":
            continue
        qualified = qualified_callee(callee_of(node), bindings)
        if qualified not in MANAGED_CLIENTS or _in_context_or_return(node):
            continue
        local_name = _assigned_local_name(node)
        if local_name is not None and _is_closed_in_function(function, local_name):
            continue
        message = f"opens '{qualified}()' without a context manager or close; {CLIENT_FIX}"
        yield Finding(parsed.path, line_of(node), CHECK_ID, Severity.ERROR, message)


def _python_client_findings(parsed: ParsedFile) -> Iterator[Finding]:
    bindings = import_bindings(parsed)
    for function in parsed.nodes_of("function_definition"):
        yield from _function_client_findings(parsed, function, bindings)


def _script_tls_findings(parsed: ParsedFile) -> Iterator[Finding]:
    for pair in parsed.nodes_of("pair"):
        key = (node_text(pair.child_by_field_name("key")) or "").strip("\"'")
        value = pair.child_by_field_name("value")
        if key == "rejectUnauthorized" and value is not None and value.type == "false":
            message = f"disables TLS certificate verification ('rejectUnauthorized: false'); {TLS_FIX}"
            yield Finding(parsed.path, line_of(pair), CHECK_ID, Severity.ERROR, message)


def check_transport_safety(parsed: ParsedFile) -> list[Finding]:
    if is_test_path(PurePath(parsed.path)):
        return []
    if parsed.language == "python":
        return [*_python_tls_findings(parsed), *_python_client_findings(parsed)]
    if parsed.language in SCRIPT_LANGUAGES:
        return list(_script_tls_findings(parsed))
    return []


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Transport and HTTP Client Safety",
    summary=(
        "Disabled TLS verification (Python verify=False / ssl=False, JS/TS rejectUnauthorized: false) and "
        "Python httpx.Client / httpx.AsyncClient / aiohttp.ClientSession instances opened inside functions "
        "without a context manager, close, return, or attribute storage. Tests are exempt."
    ),
    run=requiring(mentions_any(REQUIRED_TEXT), check_transport_safety),
)
