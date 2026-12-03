from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.nodes import FUNCTION_KINDS
from pristine.syntax.parsing import ParsedFile, all_nodes, line_of, node_text

CHECK_ID = "SAFE-17"
BODY_METHODS = frozenset({"json", "text", "arrayBuffer", "blob"})
STATUS_PROPS = frozenset({"ok", "status"})
FETCH_FIX = "check 'response.ok' or 'response.status' before reading the response body"


def _unwrap(node: Node | None) -> Node | None:
    while node is not None and node.type in {"parenthesized_expression", "await_expression"}:
        node = node.named_children[0] if node.named_children else None
    return node


def _is_fetch_call(node: Node | None) -> bool:
    call = _unwrap(node)
    if call is None or call.type != "call_expression":
        return False
    callee = callee_of(call)
    return callee in {"fetch", "globalThis.fetch", "window.fetch"}


def _inline_fetch_reads(parsed: ParsedFile) -> Iterator[Finding]:
    for call in parsed.nodes_of("call_expression"):
        fn = call.child_by_field_name("function")
        if fn is None or fn.type != "member_expression":
            continue
        member = node_text(fn.child_by_field_name("property")) or ""
        if member in BODY_METHODS and _is_fetch_call(fn.child_by_field_name("object")):
            message = f"reads fetch response '.{member}()' without checking 'response.ok'; {FETCH_FIX}"
            yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.ERROR, message)


def _fetch_vars(scope: Node) -> set[str]:
    names: set[str] = set()
    for node in all_nodes(scope):
        if node.type != "variable_declarator":
            continue
        target = node.child_by_field_name("name")
        value = node.child_by_field_name("value")
        name = node_text(target) if target is not None and target.type == "identifier" else None
        if name is not None and _is_fetch_call(value):
            names.add(name)
    return names


def _checked_and_read(scope: Node, candidates: set[str]) -> tuple[set[str], dict[str, tuple[int, str]]]:
    checked: set[str] = set()
    reads: dict[str, tuple[int, str]] = {}
    for node in all_nodes(scope):
        if node.type != "member_expression":
            continue
        obj = node.child_by_field_name("object")
        prop = node_text(node.child_by_field_name("property")) or ""
        name = node_text(obj) if obj is not None and obj.type == "identifier" else None
        if name not in candidates:
            continue
        if prop in STATUS_PROPS:
            checked.add(name)
        elif prop in BODY_METHODS and node.parent is not None and node.parent.type == "call_expression":
            reads.setdefault(name, (line_of(node), prop))
    return checked, reads


def _scope_findings(parsed: ParsedFile, scope: Node) -> Iterator[Finding]:
    candidates = _fetch_vars(scope)
    if not candidates:
        return
    checked, reads = _checked_and_read(scope, candidates)
    for name, (line, method) in sorted(reads.items()):
        if name not in checked:
            message = f"reads '{name}.{method}()' without checking '{name}.ok' or '{name}.status'; {FETCH_FIX}"
            yield Finding(parsed.path, line, CHECK_ID, Severity.ERROR, message)


def script_http_responses(parsed: ParsedFile) -> Iterator[Finding]:
    yield from _inline_fetch_reads(parsed)
    for scope in parsed.nodes_of(*FUNCTION_KINDS):
        yield from _scope_findings(parsed, scope)
