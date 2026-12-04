from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.boundary_parsing.script_zod import (
    discarded_zod_parse_finding,
    is_zod_chain,
    unwrap_script_expr,
    zod_aliases,
    zod_any_findings,
)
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
SAFE_TARGETS = frozenset({"unknown", "any", "const"})
ZOD_FIX = "parse external data through a Zod schema (Schema.parse(...)) instead of trusting its type"


def _has_arguments(call: Node) -> bool:
    args = call.child_by_field_name("arguments")
    return args is not None and any(child.type != "comment" for child in args.named_children)


def _boundary_source(node: Node | None) -> str | None:
    expr = unwrap_script_expr(node)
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
    return callee if "." in callee and method in UNVALIDATED_METHODS and not _has_arguments(expr) else None


def _assertion_finding(parsed: ParsedFile, node: Node, raw_vars: dict[str, str]) -> Finding | None:
    if len(node.named_children) < ASSERTION_PARTS:
        return None
    expression, target_node = (
        (node.named_children[0], node.named_children[-1])
        if node.type == "as_expression"
        else (node.named_children[-1], node.named_children[0])
    )
    if target_node.type == "type_arguments" and target_node.named_children:
        target_node = target_node.named_children[0]
    target = (node_text(target_node) or "").strip()
    if not target or target in SAFE_TARGETS:
        return None
    unwrapped = unwrap_script_expr(expression)
    source = _boundary_source(expression)
    if source is None and unwrapped is not None and unwrapped.type == "identifier":
        source = raw_vars.get(node_text(unwrapped) or "")
    if source is None:
        return None
    label = source if source in UNVALIDATED_PROPERTIES else f"{source}()"
    msg = f"asserts type '{target}' on unvalidated '{label}'; {ZOD_FIX}"
    return Finding(parsed.path, line_of(node), CHECK_ID, Severity.ERROR, msg)


def _annotated_variable_finding(parsed: ParsedFile, node: Node) -> Finding | None:
    type_node, value_node = node.child_by_field_name("type"), node.child_by_field_name("value")
    if type_node is None or value_node is None:
        return None
    source = _boundary_source(value_node)
    if source is None or not (source == "JSON.parse" or source.endswith(".json")):
        return None
    target = (node_text(type_node) or "").lstrip(":").strip()
    if not target or target in SAFE_TARGETS:
        return None
    msg = f"assigns unvalidated '{source}()' directly to typed '{target}'; {ZOD_FIX}"
    return Finding(parsed.path, line_of(node), CHECK_ID, Severity.ERROR, msg)


def _track_declarator(node: Node, raw_vars: dict[str, str], zod_vars: set[str], aliases: set[str]) -> None:
    name_node, value_node = node.child_by_field_name("name"), node.child_by_field_name("value")
    name = node_text(name_node) if name_node is not None and name_node.type == "identifier" else None
    if name is None:
        return
    if (src := _boundary_source(value_node)) is not None:
        raw_vars[name] = src
    if is_zod_chain(value_node, zod_vars, aliases):
        zod_vars.add(name)
    else:
        zod_vars.discard(name)


def _scope_boundary_findings(
    parsed: ParsedFile, scope: Node, zod_vars: set[str], aliases: set[str]
) -> Iterator[Finding]:
    raw_vars: dict[str, str] = {}
    for node in owned_nodes(scope, FUNCTION_KINDS):
        if node.type == "variable_declarator":
            _track_declarator(node, raw_vars, zod_vars, aliases)
            finding = _annotated_variable_finding(parsed, node)
        elif node.type in {"as_expression", "type_assertion"}:
            finding = _assertion_finding(parsed, node, raw_vars)
        elif node.type == "expression_statement":
            finding = discarded_zod_parse_finding(parsed, node, zod_vars, aliases, CHECK_ID)
        else:
            finding = None
        if finding is not None:
            yield finding


def script_boundary_parsing(parsed: ParsedFile) -> Iterator[Finding]:
    if parsed.path.endswith(DECLARATION_SUFFIXES):
        return
    aliases = zod_aliases(parsed)
    yield from zod_any_findings(parsed, aliases, CHECK_ID)
    module_zod: set[str] = set()
    yield from _scope_boundary_findings(parsed, parsed.tree.root_node, module_zod, aliases)
    for scope in parsed.nodes_of(*FUNCTION_KINDS):
        yield from _scope_boundary_findings(parsed, scope, set(module_zod), aliases)
