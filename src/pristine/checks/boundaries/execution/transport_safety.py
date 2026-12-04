from collections.abc import Iterator
from pathlib import PurePath

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.files.path_roles import is_test_path
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of, node_text, owned_nodes
from pristine.syntax.python_calls import import_bindings, qualified_callee

CHECK_ID = "SAFE-19"
MANAGED_CLIENTS = frozenset({"httpx.Client", "httpx.AsyncClient", "aiohttp.ClientSession"})
CLOSE_METHODS = frozenset({"close", "aclose"})
ENTER_CONTEXT_METHODS = frozenset({"enter_context", "enter_async_context"})
TLS_KEYWORDS = frozenset({"verify", "ssl"})
TLS_ROOTS = frozenset({"httpx", "requests", "aiohttp", "urllib", "urllib3", "ssl"})
CLIENT_CONNECTOR_NAMES = frozenset({"Client", "AsyncClient", "Session", "ClientSession", "TCPConnector"})
HTTP_METHOD_NAMES = frozenset({"get", "post", "put", "patch", "delete", "head", "options", "request"})
SCOPE_BREAK_KINDS = frozenset({"function_definition", "lambda"})
DIRECT_EXIT_KINDS = frozenset({"with_item", "return_statement", "yield"})
REQUIRED_TEXT = {
    "python": ("verify", "ssl", "Client", "ClientSession"),
    **dict.fromkeys(SCRIPT_LANGUAGES, ("rejectUnauthorized",)),
}
TLS_FIX = "keep TLS certificate verification enabled and configure trusted CA certificates instead"
CLIENT_FIX = "open HTTP clients with 'with' / 'async with' or inject a shared client from the composition root"


def _unwrap_parens(node: Node | None) -> Node | None:
    while node is not None and node.type == "parenthesized_expression":
        node = node.named_children[0] if node.named_children else None
    return node


def _is_attribute_assignment(node: Node) -> bool:
    left = node.child_by_field_name("left") if node.type == "assignment" else None
    return left is not None and left.type == "attribute"


def _is_enter_context_call(node: Node) -> bool:
    return node.type == "call" and callee_of(node).rsplit(".", 1)[-1] in ENTER_CONTEXT_METHODS


def _in_context_or_return(node: Node) -> bool:
    holder = node.parent
    while holder is not None and holder.type not in SCOPE_BREAK_KINDS:
        if (
            holder.type in DIRECT_EXIT_KINDS
            or _is_attribute_assignment(holder)
            or (holder != node and _is_enter_context_call(holder))
        ):
            return True
        holder = holder.parent
    return False


def _assigned_local_name(call: Node) -> str | None:
    parent = call.parent
    if parent is None or parent.type != "assignment":
        return None
    left = parent.child_by_field_name("left")
    return node_text(left) if left is not None and left.type == "identifier" else None


def _direct_identifier_names(node: Node) -> set[str]:
    names: set[str] = set()
    for child in node.named_children:
        unwrapped = _unwrap_parens(child)
        if unwrapped is None:
            continue
        items = unwrapped.named_children if unwrapped.type in {"tuple", "expression_list"} else [unwrapped]
        names.update(node_text(item) or "" for item in items if item.type == "identifier")
    return names


def _managed_names_from_node(node: Node) -> set[str]:
    if node.type == "call":
        callee = callee_of(node)
        recv, dot, method = callee.rpartition(".")
        if dot and method in CLOSE_METHODS:
            return {recv}
        args = node.child_by_field_name("arguments")
        return _direct_identifier_names(args) if method in ENTER_CONTEXT_METHODS and args is not None else set()
    if node.type == "with_item":
        val = node.child_by_field_name("value") or (node.named_children[0] if node.named_children else None)
        inner = val.named_children[0] if val is not None and val.type == "as_pattern" and val.named_children else val
        target = _unwrap_parens(inner)
        return {node_text(target) or ""} if target is not None and target.type == "identifier" else set()
    if node.type in {"return_statement", "yield"}:
        return _direct_identifier_names(node)
    if node.type == "assignment" and _is_attribute_assignment(node):
        right = _unwrap_parens(node.child_by_field_name("right"))
        return {node_text(right) or ""} if right is not None and right.type == "identifier" else set()
    return set()


def _enclosing_call(node: Node) -> Node | None:
    holder = node.parent
    while holder is not None:
        if holder.type == "call":
            return holder
        if holder.type in {"expression_statement", "function_definition"}:
            return None
        holder = holder.parent
    return None


def _is_http_tls_call(call: Node | None, bindings: dict[str, str], *, has_tls_import: bool) -> bool:
    if call is None:
        return False
    raw = callee_of(call)
    qualified = qualified_callee(raw, bindings) or raw
    if qualified.partition(".")[0] in TLS_ROOTS:
        return True
    tail = raw.rsplit(".", 1)[-1]
    return tail in CLIENT_CONNECTOR_NAMES or (has_tls_import and tail in HTTP_METHOD_NAMES)


def _python_tls_findings(parsed: ParsedFile, bindings: dict[str, str]) -> Iterator[Finding]:
    has_tls_import = any(target.partition(".")[0] in TLS_ROOTS for target in bindings.values())
    for keyword in parsed.nodes_of("keyword_argument"):
        name = node_text(keyword.child_by_field_name("name"))
        value = _unwrap_parens(keyword.child_by_field_name("value"))
        if (
            name in TLS_KEYWORDS
            and value is not None
            and value.type == "false"
            and _is_http_tls_call(_enclosing_call(keyword), bindings, has_tls_import=has_tls_import)
        ):
            message = f"disables TLS certificate verification ('{name}=False'); {TLS_FIX}"
            yield Finding(parsed.path, line_of(keyword), CHECK_ID, Severity.ERROR, message)


def _function_client_findings(parsed: ParsedFile, function: Node, bindings: dict[str, str]) -> Iterator[Finding]:
    nodes = list(owned_nodes(function, SCOPE_BREAK_KINDS))
    managed: set[str] = set()
    for node in nodes:
        managed.update(_managed_names_from_node(node))
    for node in nodes:
        if node.type != "call":
            continue
        qualified = qualified_callee(callee_of(node), bindings)
        if qualified not in MANAGED_CLIENTS or _in_context_or_return(node):
            continue
        local_name = _assigned_local_name(node)
        if local_name is not None and local_name in managed:
            continue
        message = f"opens '{qualified}()' without a context manager or close; {CLIENT_FIX}"
        yield Finding(parsed.path, line_of(node), CHECK_ID, Severity.ERROR, message)


def _python_client_findings(parsed: ParsedFile, bindings: dict[str, str]) -> Iterator[Finding]:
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
        bindings = import_bindings(parsed)
        return [*_python_tls_findings(parsed, bindings), *_python_client_findings(parsed, bindings)]
    if parsed.language in SCRIPT_LANGUAGES:
        return list(_script_tls_findings(parsed))
    return []


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Transport and HTTP Client Safety",
    summary=(
        "Disabled TLS verification (Python HTTP/TLS verify=False / ssl=False, JS/TS rejectUnauthorized: false) and "
        "Python httpx.Client / httpx.AsyncClient / aiohttp.ClientSession instances opened inside functions "
        "without a context manager, close, return, ExitStack, or attribute storage. Tests are exempt."
    ),
    run=requiring(mentions_any(REQUIRED_TEXT), check_transport_safety),
)
