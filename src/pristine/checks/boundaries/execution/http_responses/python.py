from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of, node_text, owned_nodes, subtree_nodes
from pristine.syntax.python_calls import import_bindings, qualified_callee

CHECK_ID = "SAFE-17"
AS_PATTERN_PARTS = 2
HTTP_LIBRARIES = frozenset({"requests", "httpx", "aiohttp"})
CLIENT_CONSTRUCTORS = frozenset({"httpx.Client", "httpx.AsyncClient", "requests.Session", "aiohttp.ClientSession"})
HTTP_METHODS = frozenset({"get", "post", "put", "patch", "delete", "head", "options", "request"})
BODY_METHODS = frozenset({"json"})
BODY_ATTRIBUTES = frozenset({"text", "content"})
STATUS_CHECKS = frozenset({"raise_for_status", "status_code", "status", "is_success", "is_error", "ok"})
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


def _is_client_type(type_node: Node | None, bindings: dict[str, str]) -> bool:
    if type_node is None:
        return False
    return any(
        node.type in {"identifier", "attribute"}
        and qualified_callee(node_text(node) or "", bindings) in CLIENT_CONSTRUCTORS
        for node in subtree_nodes(type_node)
    )


def _as_pattern_parts(node: Node) -> tuple[Node, str] | None:
    children = node.named_children
    if len(children) < AS_PATTERN_PARTS:
        return None
    target = children[1].named_children[0] if children[1].named_children else children[1]
    name = node_text(target) if target.type == "identifier" else None
    return None if name is None else (children[0], name)


def _as_pattern_client(node: Node, bindings: dict[str, str]) -> str | None:
    parts = _as_pattern_parts(node)
    return parts[1] if parts is not None and _is_client_constructor(parts[0], bindings) else None


def _assigned_client(node: Node, bindings: dict[str, str]) -> str | None:
    left = node.child_by_field_name("left")
    if left is None or left.type != "identifier":
        return None
    is_ctor = _is_client_constructor(node.child_by_field_name("right"), bindings)
    is_typed = _is_client_type(node.child_by_field_name("type"), bindings)
    return node_text(left) if is_ctor or is_typed else None


def _param_client_vars(scope: Node, bindings: dict[str, str]) -> set[str]:
    if scope.type != "function_definition":
        return set()
    params = scope.child_by_field_name("parameters")
    clients: set[str] = set()
    for param in [] if params is None else params.named_children:
        if param.type not in {"typed_parameter", "typed_default_parameter"}:
            continue
        name_node = param.child_by_field_name("name") or next(
            (child for child in param.named_children if child.type == "identifier"), None
        )
        name = node_text(name_node) if name_node is not None and name_node.type == "identifier" else None
        if name is not None and _is_client_type(param.child_by_field_name("type"), bindings):
            clients.add(name)
    return clients


def _client_vars(scope: Node, bindings: dict[str, str]) -> set[str]:
    clients = _param_client_vars(scope, bindings)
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


def _response_binding(node: Node, bindings: dict[str, str], client_vars: set[str]) -> str | None:
    if node.type == "assignment":
        left, right = node.child_by_field_name("left"), node.child_by_field_name("right")
        name = node_text(left) if left is not None and left.type == "identifier" else None
        return name if name is not None and _is_http_call(right, bindings, client_vars) else None
    if node.type == "as_pattern":
        parts = _as_pattern_parts(node)
        return parts[1] if parts is not None and _is_http_call(parts[0], bindings, client_vars) else None
    return None


def _http_response_vars(scope: Node, bindings: dict[str, str], client_vars: set[str]) -> dict[str, int]:
    responses: dict[str, int] = {}
    for node in owned_nodes(scope, SCOPE_BREAK_KINDS):
        name = _response_binding(node, bindings, client_vars)
        if name is not None:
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


def _scope_findings(
    parsed: ParsedFile, scope: Node, bindings: dict[str, str], inherited_clients: set[str]
) -> Iterator[Finding]:
    client_vars = inherited_clients | _client_vars(scope, bindings)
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
    module_clients = _client_vars(parsed.tree.root_node, bindings)
    yield from _scope_findings(parsed, parsed.tree.root_node, bindings, module_clients)
    for function in parsed.nodes_of("function_definition"):
        yield from _scope_findings(parsed, function, bindings, module_clients)
