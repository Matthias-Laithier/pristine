from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of, node_text, owned_nodes
from pristine.syntax.python_calls import import_bindings, qualified_callee

CHECK_ID = "SAFE-17"
AS_PATTERN_PARTS = 2
HTTP_LIBRARIES = frozenset({"requests", "httpx"})
CLIENT_CONSTRUCTORS = frozenset({"httpx.Client", "httpx.AsyncClient", "requests.Session", "aiohttp.ClientSession"})
HTTP_METHODS = frozenset({"get", "post", "put", "patch", "delete", "head", "options", "request"})
BODY_METHODS = frozenset({"json"})
BODY_ATTRIBUTES = frozenset({"text", "content"})
STATUS_CHECKS = frozenset({"raise_for_status", "status_code", "is_success", "is_error", "ok"})
SCOPE_BREAK_KINDS = frozenset({"function_definition", "lambda"})
HTTP_FIX = "check 'raise_for_status()' or 'status_code' before reading the response body"


def _unwrap(node: Node | None) -> Node | None:
    while node is not None and node.type in {"await", "parenthesized_expression"}:
        node = node.named_children[0] if node.named_children else None
    return node


def _is_client_constructor(node: Node | None, bindings: dict[str, str]) -> bool:
    call = _unwrap(node)
    return (
        call is not None and call.type == "call" and qualified_callee(callee_of(call), bindings) in CLIENT_CONSTRUCTORS
    )


def _as_pattern_client(node: Node, bindings: dict[str, str]) -> str | None:
    children = node.named_children
    if len(children) < AS_PATTERN_PARTS or not _is_client_constructor(children[0], bindings):
        return None
    target = children[1].named_children[0] if children[1].named_children else children[1]
    return node_text(target) if target.type == "identifier" else None


def _assigned_client(node: Node, bindings: dict[str, str]) -> str | None:
    left, right = node.child_by_field_name("left"), node.child_by_field_name("right")
    if left is not None and left.type == "identifier" and _is_client_constructor(right, bindings):
        return node_text(left)
    return None


def _client_vars(scope: Node, bindings: dict[str, str]) -> set[str]:
    clients: set[str] = set()
    for node in owned_nodes(scope, SCOPE_BREAK_KINDS):
        name = (
            _assigned_client(node, bindings)
            if node.type == "assignment"
            else _as_pattern_client(node, bindings)
            if node.type == "as_pattern"
            else None
        )
        if name is not None:
            clients.add(name)
    return clients


def _is_http_call(node: Node | None, bindings: dict[str, str], client_vars: set[str]) -> bool:
    call = _unwrap(node)
    if call is None or call.type != "call":
        return False
    callee = callee_of(call)
    receiver, sep, method = callee.rpartition(".")
    if sep and receiver in client_vars and method in HTTP_METHODS:
        return True
    qualified = qualified_callee(callee, bindings)
    if qualified is None:
        return False
    module, _, q_method = qualified.rpartition(".")
    return module.partition(".")[0] in HTTP_LIBRARIES and q_method in HTTP_METHODS


def _inline_reads(
    parsed: ParsedFile, scope: Node, bindings: dict[str, str], client_vars: set[str]
) -> Iterator[Finding]:
    for node in owned_nodes(scope, SCOPE_BREAK_KINDS):
        if node.type != "attribute":
            continue
        member = node_text(node.child_by_field_name("attribute")) or ""
        if member in BODY_METHODS | BODY_ATTRIBUTES and _is_http_call(
            node.child_by_field_name("object"), bindings, client_vars
        ):
            message = f"reads HTTP response '.{member}' without checking status; {HTTP_FIX}"
            yield Finding(parsed.path, line_of(node), CHECK_ID, Severity.ERROR, message)


def _http_response_vars(scope: Node, bindings: dict[str, str], client_vars: set[str]) -> dict[str, int]:
    responses: dict[str, int] = {}
    for node in owned_nodes(scope, SCOPE_BREAK_KINDS):
        if node.type != "assignment":
            continue
        left, right = node.child_by_field_name("left"), node.child_by_field_name("right")
        name = node_text(left) if left is not None and left.type == "identifier" else None
        if name is not None and _is_http_call(right, bindings, client_vars):
            responses.setdefault(name, line_of(node))
    return responses


def _checked_and_read_vars(scope: Node, candidates: set[str]) -> tuple[set[str], dict[str, tuple[int, str]]]:
    checked: set[str] = set()
    first_read: dict[str, tuple[int, str]] = {}
    for node in owned_nodes(scope, SCOPE_BREAK_KINDS):
        if node.type != "attribute":
            continue
        receiver = node.child_by_field_name("object")
        member = node_text(node.child_by_field_name("attribute")) or ""
        name = node_text(receiver) if receiver is not None and receiver.type == "identifier" else None
        if name not in candidates:
            continue
        if member in STATUS_CHECKS:
            checked.add(name)
        elif member in BODY_METHODS | BODY_ATTRIBUTES:
            first_read.setdefault(name, (line_of(node), member))
    return checked, first_read


def _scope_findings(parsed: ParsedFile, scope: Node, bindings: dict[str, str]) -> Iterator[Finding]:
    client_vars = _client_vars(scope, bindings)
    yield from _inline_reads(parsed, scope, bindings, client_vars)
    responses = _http_response_vars(scope, bindings, client_vars)
    if not responses:
        return
    checked, reads = _checked_and_read_vars(scope, set(responses))
    for name, (line, member) in sorted(reads.items()):
        if name not in checked:
            message = f"reads '{name}.{member}' without checking '{name}.raise_for_status()' or '{name}.status_code'; {HTTP_FIX}"
            yield Finding(parsed.path, line, CHECK_ID, Severity.ERROR, message)


def python_http_responses(parsed: ParsedFile) -> Iterator[Finding]:
    bindings = import_bindings(parsed)
    yield from _scope_findings(parsed, parsed.tree.root_node, bindings)
    for function in parsed.nodes_of("function_definition"):
        yield from _scope_findings(parsed, function, bindings)
