from collections import defaultdict
from collections.abc import Iterator
from dataclasses import dataclass
from heapq import merge

lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.boundary_parsing.script_zod import (
    SCRIPT_BOUNDARY_TOKENS,
    discarded_parse_callee,
    discarded_zod_parse_finding,
    is_zod_chain,
    unwrap_script_expr,
    zod_aliases,
    zod_any_findings,
)
from pristine.clients.script_calls import enclosing_function
from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.nodes import SyntaxNode
from pristine.syntax.parsing import ParsedFile, compact_text, line_of, node_text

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


@dataclass(frozen=True)
class _ScriptScanFlags:
    has_assertions: bool
    has_typed_json: bool
    parse_callees: dict[SyntaxNode, SyntaxNode]


def _has_arguments(call: Node) -> bool:
    args = call.child_by_field_name("arguments")
    return args is not None and any(child.type != "comment" for child in args.named_children)


def _boundary_source(node: Node | None) -> str | None:
    expr = unwrap_script_expr(node)
    if expr is None:
        return None
    if expr.type == "member_expression":
        dotted = compact_text(expr)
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
    target = (parsed.text_of(target_node) or "").strip()
    if not target or target in SAFE_TARGETS:
        return None
    source = _boundary_source(expression)
    if source is None:
        unwrapped = unwrap_script_expr(expression)
        if unwrapped is not None and unwrapped.type == "identifier":
            source = raw_vars.get(parsed.text_of(unwrapped) or "")
    if source is None:
        return None
    label = source if source in UNVALIDATED_PROPERTIES else f"{source}()"
    return Finding(
        parsed.path,
        line_of(node),
        CHECK_ID,
        Severity.ERROR,
        f"asserts type '{target}' on unvalidated '{label}'; {ZOD_FIX}",
    )


def _annotated_variable_finding(parsed: ParsedFile, node: Node) -> Finding | None:
    if (type_node := node.child_by_field_name("type")) is None:
        return None
    source = _boundary_source(node.child_by_field_name("value"))
    if source is None or not (source == "JSON.parse" or source.endswith(".json")):
        return None
    target = (parsed.text_of(type_node) or "").lstrip(":").strip()
    if not target or target in SAFE_TARGETS:
        return None
    msg = f"assigns unvalidated '{source}()' directly to typed '{target}'; {ZOD_FIX}"
    return Finding(parsed.path, line_of(node), CHECK_ID, Severity.ERROR, msg)


def _track_declarator(
    node: Node, raw_vars: dict[str, str], zod_vars: set[str], aliases: set[str], flags: _ScriptScanFlags
) -> None:
    value_node = node.child_by_field_name("value")
    src = _boundary_source(value_node) if flags.has_assertions else None
    if not flags.parse_callees and src is None:
        return
    name_node = node.child_by_field_name("name")
    if name_node is None or name_node.type != "identifier" or (name := node_text(name_node)) is None:
        return
    if src is not None:
        raw_vars[name] = src
    if flags.parse_callees:
        if is_zod_chain(value_node, zod_vars, aliases):
            zod_vars.add(name)
        else:
            zod_vars.discard(name)


def _scan_scope_nodes(
    parsed: ParsedFile, nodes: list[Node], zod_vars: set[str], aliases: set[str], flags: _ScriptScanFlags
) -> Iterator[Finding]:
    raw_vars: dict[str, str] = {}
    for node in nodes:
        if node.type == "variable_declarator":
            _track_declarator(node, raw_vars, zod_vars, aliases, flags)
            finding = _annotated_variable_finding(parsed, node) if flags.has_typed_json else None
        elif node.type in {"as_expression", "type_assertion"}:
            finding = _assertion_finding(parsed, node, raw_vars)
        else:
            finding = discarded_zod_parse_finding(parsed, node, flags.parse_callees[node], zod_vars, aliases, CHECK_ID)
        if finding is not None:
            yield finding


def _scoped_boundary_findings(parsed: ParsedFile, aliases: set[str], flags: _ScriptScanFlags) -> Iterator[Finding]:
    kinds = ["variable_declarator"]
    if flags.has_assertions:
        kinds.extend(("as_expression", "type_assertion"))
    root = parsed.root
    by_scope: dict[Node, list[Node]] = defaultdict(list)
    nodes = parsed.nodes_of(*kinds)
    ordered = (
        merge(nodes, flags.parse_callees, key=lambda n: (n.start_byte, -n.end_byte)) if flags.parse_callees else nodes
    )
    for node in ordered:
        by_scope[enclosing_function(node) or root].append(node)
    module_zod: set[str] = set()
    if (root_nodes := by_scope.pop(root, None)) is not None:
        yield from _scan_scope_nodes(parsed, root_nodes, module_zod, aliases, flags)
    for scope_nodes in by_scope.values():
        yield from _scan_scope_nodes(parsed, scope_nodes, set(module_zod), aliases, flags)


def script_boundary_parsing(parsed: ParsedFile) -> Iterator[Finding]:
    if parsed.path.endswith(DECLARATION_SUFFIXES):
        return
    text, by_type = parsed.text, parsed.nodes_by_type
    has_any = "call_expression" in by_type and "any" in text and (".any" in text or "z." in text or "zod" in text)
    flags = _ScriptScanFlags(
        has_assertions=("as_expression" in by_type or "type_assertion" in by_type)
        and any(token in text for token in SCRIPT_BOUNDARY_TOKENS),
        has_typed_json="type_annotation" in by_type and ("json" in text or "JSON" in text),
        parse_callees={
            node: callee
            for node in (by_type.get("expression_statement", ()) if "parse" in text else ())
            if not parsed.is_ascii or text.find("parse", node.start_byte, node.end_byte) != -1
            if (callee := discarded_parse_callee(node)) is not None
        },
    )
    aliases = zod_aliases(parsed) if has_any or flags.parse_callees else set()
    if has_any:
        yield from zod_any_findings(parsed, aliases, CHECK_ID)
    if flags.has_assertions or flags.parse_callees:
        yield from _scoped_boundary_findings(parsed, aliases, flags)
    elif flags.has_typed_json:
        yield from (
            finding
            for node in parsed.nodes_of("variable_declarator")
            if (finding := _annotated_variable_finding(parsed, node)) is not None
        )
