from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, all_nodes, line_of, node_text
from pristine.syntax.python_calls import import_bindings, qualified_callee

CHECK_ID = "SAFE-17"
HTTP_LIBRARIES = frozenset({"requests", "httpx"})
HTTP_METHODS = frozenset({"get", "post", "put", "patch", "delete", "head", "options", "request"})
BODY_METHODS = frozenset({"json"})
BODY_ATTRIBUTES = frozenset({"text", "content"})
STATUS_CHECKS = frozenset({"raise_for_status", "status_code", "is_success", "is_error", "ok"})
HTTP_FIX = "check 'raise_for_status()' or 'status_code' before reading the response body"


def _unwrap(node: Node | None) -> Node | None:
    while node is not None and node.type in {"await", "parenthesized_expression"}:
        node = node.named_children[0] if node.named_children else None
    return node


def _is_http_call(node: Node | None, bindings: dict[str, str]) -> bool:
    call = _unwrap(node)
    if call is None or call.type != "call":
        return False
    qualified = qualified_callee(callee_of(call), bindings)
    if qualified is None:
        return False
    module, _, method = qualified.rpartition(".")
    root = module.partition(".")[0]
    return root in HTTP_LIBRARIES and method in HTTP_METHODS


def _inline_reads(parsed: ParsedFile, bindings: dict[str, str]) -> Iterator[Finding]:
    for attr in parsed.nodes_of("attribute"):
        member = node_text(attr.child_by_field_name("attribute")) or ""
        if member not in BODY_METHODS | BODY_ATTRIBUTES:
            continue
        receiver = attr.child_by_field_name("object")
        if _is_http_call(receiver, bindings):
            message = f"reads HTTP response '.{member}' without checking status; {HTTP_FIX}"
            yield Finding(parsed.path, line_of(attr), CHECK_ID, Severity.ERROR, message)


def _http_response_vars(function: Node, bindings: dict[str, str]) -> dict[str, int]:
    responses: dict[str, int] = {}
    for node in all_nodes(function):
        if node.type != "assignment":
            continue
        left = node.child_by_field_name("left")
        right = node.child_by_field_name("right")
        name = node_text(left) if left is not None and left.type == "identifier" else None
        if name is not None and _is_http_call(right, bindings):
            responses.setdefault(name, line_of(node))
    return responses


def _checked_and_read_vars(function: Node, candidates: set[str]) -> tuple[set[str], dict[str, tuple[int, str]]]:
    checked: set[str] = set()
    first_read: dict[str, tuple[int, str]] = {}
    for node in all_nodes(function):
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


def _function_findings(parsed: ParsedFile, function: Node, bindings: dict[str, str]) -> Iterator[Finding]:
    responses = _http_response_vars(function, bindings)
    if not responses:
        return
    checked, reads = _checked_and_read_vars(function, set(responses))
    for name, (line, member) in sorted(reads.items()):
        if name not in checked:
            message = f"reads '{name}.{member}' without checking '{name}.raise_for_status()' or '{name}.status_code'; {HTTP_FIX}"
            yield Finding(parsed.path, line, CHECK_ID, Severity.ERROR, message)


def python_http_responses(parsed: ParsedFile) -> Iterator[Finding]:
    bindings = import_bindings(parsed)
    yield from _inline_reads(parsed, bindings)
    for function in parsed.nodes_of("function_definition"):
        yield from _function_findings(parsed, function, bindings)
