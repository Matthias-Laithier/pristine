from collections import defaultdict
from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import requiring
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of, node_text, owned_nodes
from pristine.syntax.python_calls import import_bindings, qualified_callee
from pristine.syntax.python_scopes import ancestors

CHECK_ID = "SAFE-19"
MANAGED_CLIENTS = frozenset({"httpx.Client", "httpx.AsyncClient", "aiohttp.ClientSession"})
MANAGED_ROOTS = frozenset({"httpx", "aiohttp"})
CLOSE_METHODS = frozenset({"close", "aclose"})
ENTER_CONTEXT_METHODS = frozenset({"enter_context", "enter_async_context"})
TLS_KEYWORDS = frozenset({"verify", "ssl"})
TLS_ROOTS = frozenset({"httpx", "requests", "aiohttp", "urllib", "urllib3", "ssl"})
CLIENT_CONNECTOR_NAMES = frozenset({"Client", "AsyncClient", "Session", "ClientSession", "TCPConnector"})
HTTP_METHOD_NAMES = frozenset({"get", "post", "put", "patch", "delete", "head", "options", "request"})
SCOPE_BREAK_KINDS = frozenset({"function_definition", "lambda"})
DIRECT_EXIT_KINDS = frozenset({"with_item", "return_statement", "yield"})
TLS_FIX = "keep TLS certificate verification enabled and configure trusted CA certificates instead"
CLIENT_FIX = "open HTTP clients with 'with' / 'async with' or inject a shared client from the composition root"


def _may_violate_transport_safety(parsed: ParsedFile) -> bool:
    if parsed.is_test:
        return False
    text = parsed.text
    if parsed.language == "python":
        return (
            ("False" in text and ("verify" in text or "ssl" in text))
            or ("httpx" in text and "Client" in text)
            or ("aiohttp" in text and "ClientSession" in text)
        )
    return parsed.language in SCRIPT_LANGUAGES and "rejectUnauthorized" in text and "false" in text


def _unwrap_parens(node: Node | None) -> Node | None:
    while node is not None and node.type == "parenthesized_expression":
        node = node.named_children[0] if node.named_children else None
    return node


def _is_attribute_assignment(node: Node) -> bool:
    left = node.child_by_field_name("left") if node.type == "assignment" else None
    return left is not None and left.type == "attribute"


def _in_context_or_return(node: Node) -> bool:
    for holder in ancestors(node):
        if holder.type in SCOPE_BREAK_KINDS:
            return False
        if (
            holder.type in DIRECT_EXIT_KINDS
            or _is_attribute_assignment(holder)
            or (holder.type == "call" and callee_of(holder).rsplit(".", 1)[-1] in ENTER_CONTEXT_METHODS)
        ):
            return True
    return False


def _assigned_local_name(call: Node) -> str | None:
    parent = call.parent
    left = parent.child_by_field_name("left") if parent is not None and parent.type == "assignment" else None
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
        recv, dot, method = callee_of(node).rpartition(".")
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
    for holder in ancestors(node):
        if holder.type == "call":
            return holder
        if holder.type in {"expression_statement", "function_definition"}:
            return None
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
        name = parsed.text_of(keyword.child_by_field_name("name"))
        value = _unwrap_parens(keyword.child_by_field_name("value"))
        if (
            name in TLS_KEYWORDS
            and value is not None
            and value.type == "false"
            and _is_http_tls_call(_enclosing_call(keyword), bindings, has_tls_import=has_tls_import)
        ):
            message = f"disables TLS certificate verification ('{name}=False'); {TLS_FIX}"
            yield Finding(parsed.path, line_of(keyword), CHECK_ID, Severity.ERROR, message)


def _python_client_findings(parsed: ParsedFile, bindings: dict[str, str]) -> Iterator[Finding]:
    candidates_by_fn: dict[Node, list[tuple[Node, str]]] = defaultdict(list)
    for call in parsed.nodes_of("call"):
        qualified = qualified_callee(callee_of(call), bindings)
        if qualified not in MANAGED_CLIENTS or _in_context_or_return(call):
            continue
        scope = next((parent for parent in ancestors(call) if parent.type in SCOPE_BREAK_KINDS), None)
        if scope is not None and scope.type == "function_definition":
            candidates_by_fn[scope].append((call, qualified))
    for function, calls in candidates_by_fn.items():
        managed = {name for node in owned_nodes(function, SCOPE_BREAK_KINDS) for name in _managed_names_from_node(node)}
        yield from (
            Finding(
                parsed.path,
                line_of(call),
                CHECK_ID,
                Severity.ERROR,
                f"opens '{qualified}()' without a context manager or close; {CLIENT_FIX}",
            )
            for call, qualified in calls
            if (local_name := _assigned_local_name(call)) is None or local_name not in managed
        )


def _script_tls_findings(parsed: ParsedFile) -> Iterator[Finding]:
    for pair in parsed.nodes_of("pair"):
        key = (parsed.text_of(pair.child_by_field_name("key")) or "").strip("\"'")
        value = pair.child_by_field_name("value")
        if key == "rejectUnauthorized" and value is not None and value.type == "false":
            message = f"disables TLS certificate verification ('rejectUnauthorized: false'); {TLS_FIX}"
            yield Finding(parsed.path, line_of(pair), CHECK_ID, Severity.ERROR, message)


def check_transport_safety(parsed: ParsedFile) -> list[Finding]:
    if parsed.is_test:
        return []
    if parsed.language in SCRIPT_LANGUAGES:
        return list(_script_tls_findings(parsed))
    if parsed.language != "python":
        return []
    bindings, text = import_bindings(parsed), parsed.text
    findings = (
        list(_python_tls_findings(parsed, bindings)) if "False" in text and ("verify" in text or "ssl" in text) else []
    )
    if any(target.partition(".")[0] in MANAGED_ROOTS for target in bindings.values()):
        findings.extend(_python_client_findings(parsed, bindings))
    return findings


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Transport and HTTP Client Safety",
    summary=(
        "Disabled TLS verification (Python HTTP/TLS verify=False / ssl=False, JS/TS rejectUnauthorized: false) and "
        "Python httpx.Client / httpx.AsyncClient / aiohttp.ClientSession instances opened inside functions "
        "without a context manager, close, return, ExitStack, or attribute storage. Tests are exempt."
    ),
    run=requiring(_may_violate_transport_safety, check_transport_safety),
)
