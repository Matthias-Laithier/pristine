from collections import defaultdict
from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of, node_text, subtree_nodes
from pristine.syntax.python_calls import import_bindings, qualified_callee
from pristine.syntax.python_scopes import ancestors

CHECK_ID = "SAFE-17"
AS_PATTERN_PARTS = 2
HTTP_LIBRARIES = frozenset({"requests", "httpx", "aiohttp"})
CLIENT_CONSTRUCTORS = frozenset({"httpx.Client", "httpx.AsyncClient", "requests.Session", "aiohttp.ClientSession"})
HTTP_METHODS = frozenset({"get", "post", "put", "patch", "delete", "head", "options", "request"})
BODY_MEMBERS = frozenset({"json", "text", "content"})
STATUS_CHECKS = frozenset({"raise_for_status", "status_code", "status", "is_success", "is_error", "ok"})
BODY_AND_STATUS = BODY_MEMBERS | STATUS_CHECKS
HTTP_FIX = "check 'raise_for_status()' or 'status_code' before reading the response body"


def _unwrap(node: Node | None) -> Node | None:
    while node is not None and node.type in {"await", "parenthesized_expression"}:
        node = node.named_children[0] if node.named_children else None
    return node


def _owner_scope(node: Node, root: Node) -> Node | None:
    scope = next((parent for parent in ancestors(node) if parent.type in {"function_definition", "lambda"}), root)
    return None if scope.type == "lambda" else scope


def _is_client_constructor(node: Node | None, bindings: dict[str, str]) -> bool:
    call = _unwrap(node)
    return (
        call is not None and call.type == "call" and qualified_callee(callee_of(call), bindings) in CLIENT_CONSTRUCTORS
    )


def _is_client_type(type_node: Node | None, bindings: dict[str, str]) -> bool:
    return type_node is not None and any(
        n.type in {"identifier", "attribute"} and qualified_callee(node_text(n) or "", bindings) in CLIENT_CONSTRUCTORS
        for n in subtree_nodes(type_node)
    )


def _binding_parts(node: Node) -> tuple[Node | None, str] | None:
    if node.type == "assignment":
        left = node.child_by_field_name("left")
        return (
            (node.child_by_field_name("right"), node_text(left) or "") if left and left.type == "identifier" else None
        )
    children = node.named_children
    if len(children) < AS_PATTERN_PARTS:
        return None
    target = children[1].named_children[0] if children[1].named_children else children[1]
    return (children[0], node_text(target) or "") if target.type == "identifier" else None


def _param_client_names(parsed: ParsedFile, fn: Node, bindings: dict[str, str]) -> Iterator[str]:
    params = fn.child_by_field_name("parameters")
    for param in () if params is None else params.named_children:
        if param.type not in {"typed_parameter", "typed_default_parameter"}:
            continue
        name_node = param.child_by_field_name("name") or next(
            (c for c in param.named_children if c.type == "identifier"), None
        )
        if (
            name_node is not None
            and name_node.type == "identifier"
            and _is_client_type(param.child_by_field_name("type"), bindings)
        ):
            yield parsed.text_of(name_node) or ""


def _binding_client_name(node: Node, bindings: dict[str, str]) -> str | None:
    parts = _binding_parts(node)
    if parts is None:
        return None
    value, name = parts
    is_client = _is_client_constructor(value, bindings) or (
        node.type == "assignment" and _is_client_type(node.child_by_field_name("type"), bindings)
    )
    return name if is_client else None


def _client_vars_by_scope(
    parsed: ParsedFile, bindings: dict[str, str], binding_nodes: list[Node], root: Node
) -> dict[Node, set[str]]:
    clients: dict[Node, set[str]] = defaultdict(set)
    if "Client" not in parsed.text and "Session" not in parsed.text:
        return clients
    for fn in parsed.nodes_of("function_definition"):
        clients[fn].update(_param_client_names(parsed, fn, bindings))
    for node in binding_nodes:
        if (name := _binding_client_name(node, bindings)) is not None and (
            scope := _owner_scope(node, root)
        ) is not None:
            clients[scope].add(name)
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


def _scope_clients(
    scope: Node, root: Node, module_clients: set[str], clients_by_scope: dict[Node, set[str]]
) -> set[str]:
    own = clients_by_scope.get(scope)
    return module_clients if own is None or scope == root else module_clients | own


def _unchecked_findings(
    path: str, checked: dict[Node, set[str]], first_read: dict[Node, dict[str, tuple[int, str]]]
) -> Iterator[Finding]:
    yield from (
        Finding(
            path,
            line,
            CHECK_ID,
            Severity.ERROR,
            f"reads '{name}.{member}' without checking '{name}.raise_for_status()' or '{name}.status_code'; {HTTP_FIX}",
        )
        for scope, reads in first_read.items()
        for name, (line, member) in sorted(reads.items())
        if name not in checked.get(scope, ())
    )


def _inline_read_finding(
    parsed: ParsedFile, node: Node, member: str, obj: Node | None, bindings: dict[str, str], client_vars: set[str]
) -> Finding | None:
    if member not in BODY_MEMBERS or not _is_http_call(obj, bindings, client_vars):
        return None
    msg = f"reads HTTP response '.{member}' without checking status; {HTTP_FIX}"
    return Finding(parsed.path, line_of(node), CHECK_ID, Severity.ERROR, msg)


def _scan_attributes(
    parsed: ParsedFile,
    bindings: dict[str, str],
    clients_by_scope: dict[Node, set[str]],
    responses: dict[Node, set[str]],
) -> list[Finding]:
    root, module_clients = parsed.root, clients_by_scope.get(parsed.root, set())
    checked: dict[Node, set[str]] = defaultdict(set)
    first_read: dict[Node, dict[str, tuple[int, str]]] = defaultdict(dict)
    findings: list[Finding] = []
    for node in parsed.nodes_of("attribute"):
        member = parsed.text_of(node.child_by_field_name("attribute")) or ""
        if member not in BODY_AND_STATUS or (scope := _owner_scope(node, root)) is None:
            continue
        obj = node.child_by_field_name("object")
        clients = _scope_clients(scope, root, module_clients, clients_by_scope)
        if (finding := _inline_read_finding(parsed, node, member, obj, bindings, clients)) is not None:
            findings.append(finding)
        if (
            obj is None
            or obj.type != "identifier"
            or (name := parsed.text_of(obj) or "") not in responses.get(scope, ())
        ):
            continue
        if member in STATUS_CHECKS:
            checked[scope].add(name)
        else:
            first_read[scope].setdefault(name, (line_of(node), member))
    return [*findings, *_unchecked_findings(parsed.path, checked, first_read)]


def python_http_responses(parsed: ParsedFile) -> Iterator[Finding]:
    bindings = import_bindings(parsed)
    if not any(target.partition(".")[0] in HTTP_LIBRARIES for target in bindings.values()):
        return
    root = parsed.root
    binding_nodes = parsed.nodes_of("assignment", "as_pattern")
    clients_by_scope = _client_vars_by_scope(parsed, bindings, binding_nodes, root)
    module_clients = clients_by_scope.get(root, set())
    responses: dict[Node, set[str]] = defaultdict(set)
    for node in binding_nodes:
        parts = _binding_parts(node)
        if parts is None or (scope := _owner_scope(node, root)) is None:
            continue
        if _is_http_call(parts[0], bindings, _scope_clients(scope, root, module_clients, clients_by_scope)):
            responses[scope].add(parts[1])
    yield from sorted(_scan_attributes(parsed, bindings, clients_by_scope, responses), key=lambda f: f.line)
