from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.nodes import FUNCTION_KINDS
from pristine.syntax.parsing import ParsedFile, line_of, node_text, owned_nodes

CHECK_ID = "SAFE-16"
ASSERTION_PARTS = 2
DECLARATION_SUFFIXES = (".d.ts", ".d.mts", ".d.cts")
UNVALIDATED_CALLEES = frozenset(
    {
        "JSON.parse",
        "localStorage.getItem",
        "window.localStorage.getItem",
        "globalThis.localStorage.getItem",
        "sessionStorage.getItem",
        "window.sessionStorage.getItem",
        "globalThis.sessionStorage.getItem",
    }
)
UNVALIDATED_METHODS = frozenset({"json", "text", "formData"})
SAFE_TARGETS = frozenset({"unknown", "any", "const"})
ZOD_FIX = "parse external data through a Zod schema (Schema.parse(...)) instead of trusting its type"
ZOD_ANY_FIX = "replace 'z.any()' with an explicit Zod schema or 'z.unknown()' and narrow it"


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


def _assertion_finding(parsed: ParsedFile, node: Node, raw_vars: dict[str, str]) -> Finding | None:
    if len(node.named_children) < ASSERTION_PARTS:
        return None
    if node.type == "as_expression":
        expression, target_node = node.named_children[0], node.named_children[-1]
    else:
        target_node, expression = node.named_children[0], node.named_children[-1]
    target = (node_text(target_node) or "").strip()
    if not target or target in SAFE_TARGETS:
        return None
    unwrapped = _unwrap(expression)
    source = _boundary_source(expression)
    if source is None and unwrapped is not None and unwrapped.type == "identifier":
        source = raw_vars.get(node_text(unwrapped) or "")
    if source is None:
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


def _raw_binding(node: Node) -> tuple[str, str] | None:
    name_node, value_node = node.child_by_field_name("name"), node.child_by_field_name("value")
    if name_node is None or name_node.type != "identifier":
        return None
    name, src = node_text(name_node), _boundary_source(value_node)
    return None if name is None or src is None else (name, src)


def _scope_boundary_findings(parsed: ParsedFile, scope: Node) -> Iterator[Finding]:
    raw_vars: dict[str, str] = {}
    for node in owned_nodes(scope, FUNCTION_KINDS):
        if node.type == "variable_declarator" and (binding := _raw_binding(node)) is not None:
            raw_vars[binding[0]] = binding[1]
        finding = (
            _annotated_variable_finding(parsed, node)
            if node.type == "variable_declarator"
            else _assertion_finding(parsed, node, raw_vars)
            if node.type in {"as_expression", "type_assertion"}
            else None
        )
        if finding is not None:
            yield finding


def _zod_any_findings(parsed: ParsedFile) -> Iterator[Finding]:
    for call in parsed.nodes_of("call_expression"):
        if callee_of(call) == "z.any":
            yield Finding(
                parsed.path,
                line_of(call),
                CHECK_ID,
                Severity.ERROR,
                f"bypasses Zod validation with 'z.any()'; {ZOD_ANY_FIX}",
            )


def script_boundary_parsing(parsed: ParsedFile) -> Iterator[Finding]:
    if parsed.path.endswith(DECLARATION_SUFFIXES):
        return
    yield from _zod_any_findings(parsed)
    yield from _scope_boundary_findings(parsed, parsed.tree.root_node)
    for scope in parsed.nodes_of(*FUNCTION_KINDS):
        yield from _scope_boundary_findings(parsed, scope)
