from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of, node_text

CHECK_ID = "SAFE-16"
ASSERTION_PARTS = 2
DECLARATION_SUFFIXES = (".d.ts", ".d.mts", ".d.cts")
UNVALIDATED_CALLEES = frozenset({"JSON.parse", "localStorage.getItem", "sessionStorage.getItem"})
UNVALIDATED_METHODS = frozenset({"json", "text", "formData"})
SAFE_TARGETS = frozenset({"unknown", "any", "const"})
ZOD_FIX = "parse external data through a Zod schema (Schema.parse(...)) instead of trusting its type"


def _unwrap(node: Node | None) -> Node | None:
    while node is not None and node.type in {"parenthesized_expression", "await_expression"}:
        node = node.named_children[0] if node.named_children else None
    return node


def _boundary_source(node: Node | None) -> str | None:
    call = _unwrap(node)
    if call is None or call.type != "call_expression":
        return None
    callee = callee_of(call)
    if callee in UNVALIDATED_CALLEES:
        return callee
    method = callee.rsplit(".", 1)[-1]
    if "." in callee and method in UNVALIDATED_METHODS:
        return callee
    return None


def _assertion_finding(parsed: ParsedFile, node: Node) -> Finding | None:
    if len(node.named_children) < ASSERTION_PARTS:
        return None
    if node.type == "as_expression":
        expression, target_node = node.named_children[0], node.named_children[-1]
    else:
        target_node, expression = node.named_children[0], node.named_children[-1]
    target = (node_text(target_node) or "").strip()
    source = _boundary_source(expression)
    if source is None or not target or target in SAFE_TARGETS:
        return None
    message = f"asserts type '{target}' on unvalidated '{source}()'; {ZOD_FIX}"
    return Finding(parsed.path, line_of(node), CHECK_ID, Severity.ERROR, message)


def _annotated_variable_finding(parsed: ParsedFile, node: Node) -> Finding | None:
    type_node = node.child_by_field_name("type")
    value_node = node.child_by_field_name("value")
    if type_node is None or value_node is None:
        return None
    source = _boundary_source(value_node)
    if source is None or not (source == "JSON.parse" or source.endswith(".json")):
        return None
    target = (node_text(type_node) or "").lstrip(":").strip()
    if not target or target in SAFE_TARGETS:
        return None
    message = f"assigns unvalidated '{source}()' directly to typed '{target}'; {ZOD_FIX}"
    return Finding(parsed.path, line_of(node), CHECK_ID, Severity.ERROR, message)


def script_boundary_parsing(parsed: ParsedFile) -> Iterator[Finding]:
    if parsed.path.endswith(DECLARATION_SUFFIXES):
        return
    for node in parsed.nodes_of("as_expression", "type_assertion"):
        finding = _assertion_finding(parsed, node)
        if finding is not None:
            yield finding
    for node in parsed.nodes_of("variable_declarator"):
        finding = _annotated_variable_finding(parsed, node)
        if finding is not None:
            yield finding
