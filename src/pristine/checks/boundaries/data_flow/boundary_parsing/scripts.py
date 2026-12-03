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
        "searchParams.get",
        "URLSearchParams.get",
        "Object.fromEntries",
        "useLoaderData",
        "useRouteLoaderData",
    }
)
UNVALIDATED_PROPERTIES = frozenset({"history.state", "window.history.state", "globalThis.history.state"})
UNVALIDATED_METHODS = frozenset({"json", "text", "formData"})
ZOD_PARSE_METHODS = frozenset({"parse", "parseAsync"})
SAFE_TARGETS = frozenset({"unknown", "any", "const"})
ZOD_FIX = "parse external data through a Zod schema (Schema.parse(...)) instead of trusting its type"
ZOD_ANY_FIX = "replace 'z.any()' with an explicit Zod schema or 'z.unknown()' and narrow it"
ZOD_DISCARD_MESSAGE = (
    "discards Zod '.parse()' return value (which strips unknown keys and applies defaults/transforms); "
    "assign and use the parsed result"
)


def _unwrap(node: Node | None) -> Node | None:
    while node is not None and node.type in {"parenthesized_expression", "await_expression"}:
        node = node.named_children[0] if node.named_children else None
    return node


def _boundary_source(node: Node | None) -> str | None:
    expr = _unwrap(node)
    if expr is None:
        return None
    if expr.type == "member_expression":
        dotted = "".join((node_text(expr) or "").split())
        return dotted if dotted in UNVALIDATED_PROPERTIES else None
    if expr.type != "call_expression":
        return None
    callee = callee_of(expr)
    if callee in UNVALIDATED_CALLEES or callee.endswith(".searchParams.get"):
        return callee
    method = callee.rsplit(".", 1)[-1]
    return callee if "." in callee and method in UNVALIDATED_METHODS else None


def _chain_step(node: Node) -> Node | None:
    if node.type == "call_expression":
        return _unwrap(node.child_by_field_name("function"))
    if node.type == "member_expression":
        return _unwrap(node.child_by_field_name("object"))
    return None


def _is_zod_chain(node: Node | None, zod_vars: set[str]) -> bool:
    current = _unwrap(node)
    if current is None or current.type != "call_expression":
        return False
    while (nxt := _chain_step(current)) is not None:
        name = node_text(nxt) or "" if nxt.type == "identifier" else ""
        if current.type == "member_expression" and (name == "z" or name in zod_vars or name.endswith("Schema")):
            return True
        current = nxt
    return False


def _is_zod_schema(node: Node | None, zod_vars: set[str]) -> bool:
    expr = _unwrap(node)
    if expr is None:
        return False
    if expr.type == "identifier":
        name = node_text(expr) or ""
        return name in zod_vars or name.endswith("Schema")
    return _is_zod_chain(expr, zod_vars)


def _discarded_zod_parse_finding(parsed: ParsedFile, node: Node, zod_vars: set[str]) -> Finding | None:
    call = _unwrap(node.named_children[0]) if node.named_children else None
    callee_node = call.child_by_field_name("function") if call is not None and call.type == "call_expression" else None
    if callee_node is None or callee_node.type != "member_expression":
        return None
    if node_text(callee_node.child_by_field_name("property")) not in ZOD_PARSE_METHODS:
        return None
    if not _is_zod_schema(callee_node.child_by_field_name("object"), zod_vars):
        return None
    return Finding(parsed.path, line_of(node), CHECK_ID, Severity.ERROR, ZOD_DISCARD_MESSAGE)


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
    label = source if source in UNVALIDATED_PROPERTIES else f"{source}()"
    message = f"asserts type '{target}' on unvalidated '{label}'; {ZOD_FIX}"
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


def _track_declarator(node: Node, raw_vars: dict[str, str], zod_vars: set[str]) -> None:
    name_node, value_node = node.child_by_field_name("name"), node.child_by_field_name("value")
    if name_node is None or name_node.type != "identifier":
        return
    name = node_text(name_node)
    if name is None:
        return
    if (src := _boundary_source(value_node)) is not None:
        raw_vars[name] = src
    if _is_zod_chain(value_node, zod_vars):
        zod_vars.add(name)
    else:
        zod_vars.discard(name)


def _node_finding(parsed: ParsedFile, node: Node, raw_vars: dict[str, str], zod_vars: set[str]) -> Finding | None:
    if node.type == "variable_declarator":
        return _annotated_variable_finding(parsed, node)
    if node.type in {"as_expression", "type_assertion"}:
        return _assertion_finding(parsed, node, raw_vars)
    if node.type == "expression_statement":
        return _discarded_zod_parse_finding(parsed, node, zod_vars)
    return None


def _scope_boundary_findings(parsed: ParsedFile, scope: Node, zod_vars: set[str]) -> Iterator[Finding]:
    raw_vars: dict[str, str] = {}
    for node in owned_nodes(scope, FUNCTION_KINDS):
        if node.type == "variable_declarator":
            _track_declarator(node, raw_vars, zod_vars)
        if (finding := _node_finding(parsed, node, raw_vars, zod_vars)) is not None:
            yield finding


def _zod_any_findings(parsed: ParsedFile) -> Iterator[Finding]:
    message = f"bypasses Zod validation with 'z.any()'; {ZOD_ANY_FIX}"
    for call in parsed.nodes_of("call_expression"):
        if callee_of(call) == "z.any":
            yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.ERROR, message)


def script_boundary_parsing(parsed: ParsedFile) -> Iterator[Finding]:
    if parsed.path.endswith(DECLARATION_SUFFIXES):
        return
    yield from _zod_any_findings(parsed)
    module_zod: set[str] = set()
    yield from _scope_boundary_findings(parsed, parsed.tree.root_node, module_zod)
    for scope in parsed.nodes_of(*FUNCTION_KINDS):
        yield from _scope_boundary_findings(parsed, scope, set(module_zod))
