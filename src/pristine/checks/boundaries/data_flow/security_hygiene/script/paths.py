from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.security_hygiene.patterns import error_finding
from pristine.clients.literals import string_content
from pristine.reports.findings import Finding
from pristine.syntax import parsing as sp
from pristine.syntax.calls import callee_of
from pristine.syntax.nodes import FUNCTION_KINDS

ROUTE_PARAM_OBJECTS = frozenset({"req.params", "req.query", "request.params", "request.query", "params"})
ROUTE_PARAM_CALLS = frozenset({"c.req.param", "c.req.query", "ctx.req.param", "ctx.req.query"})
PATH_MODULE_SPECIFIERS, PATH_JOIN_METHODS = frozenset({"path", "node:path"}), frozenset({"join", "resolve"})
TRAVERSAL_FIX = "resolve the path and verify containment with startsWith(), path.relative(), or path.isAbsolute()"


def _path_specifier_alias(spec: Node) -> str | None:
    if (
        spec.type != "import_specifier"
        or (imported := sp.node_text(spec.child_by_field_name("name")) or "") not in PATH_JOIN_METHODS
    ):
        return None
    return sp.node_text(spec.child_by_field_name("alias")) or imported


def _imported_path_fns(parsed: sp.ParsedFile) -> set[str]:
    names: set[str] = set()
    for stmt in parsed.nodes_of("import_statement"):
        if string_content(stmt.child_by_field_name("source")) not in PATH_MODULE_SPECIFIERS:
            continue
        names.update(
            a for spec in sp.owned_nodes(stmt, FUNCTION_KINDS) if (a := _path_specifier_alias(spec)) is not None
        )
    return names


def _unwrap_await(node: Node | None) -> Node | None:
    while node is not None and node.type in {"await_expression", "parenthesized_expression"}:
        node = node.named_children[0] if node.named_children else None
    return node


def _is_route_param_expr(node: Node | None) -> bool:
    expr = _unwrap_await(node)
    if expr is None:
        return False
    if expr.type in {"member_expression", "subscript_expression"}:
        return sp.compact_text(expr.child_by_field_name("object")) in ROUTE_PARAM_OBJECTS
    return expr.type == "call_expression" and callee_of(expr) in ROUTE_PARAM_CALLS


def _is_route_param_source(node: Node | None) -> bool:
    return (expr := _unwrap_await(node)) is not None and (
        sp.compact_text(expr) in ROUTE_PARAM_OBJECTS or _is_route_param_expr(expr)
    )


def _destructured_names(pattern: Node) -> list[str]:
    names: list[str] = []
    for child in pattern.named_children:
        target = child.child_by_field_name("value") if child.type == "pair_pattern" else child
        if (
            target is not None
            and target.type in {"shorthand_property_identifier_pattern", "identifier"}
            and (text := sp.node_text(target)) is not None
        ):
            names.append(text)
    return names


def _has_script_containment(fn: Node, param_vars: set[str]) -> bool:
    for node in sp.owned_nodes(fn, FUNCTION_KINDS):
        if node.type != "call_expression":
            continue
        callee = callee_of(node)
        receiver, _, tail = callee.rpartition(".")
        if tail in {"relative", "isAbsolute"}:
            return True
        if (
            tail == "startsWith"
            and receiver not in param_vars
            and not receiver.startswith(("req.", "request.", "params."))
        ):
            return True
    return False


def _is_path_join_call(call: Node, imported_fns: set[str]) -> bool:
    return (callee := callee_of(call)) in {"path.join", "path.resolve"} or callee in imported_fns


def _arg_uses_route_param(arg: Node, param_vars: set[str]) -> str | None:
    if _is_route_param_expr(arg):
        return sp.compact_text(arg)
    if arg.type != "identifier":
        return None
    name = sp.node_text(arg) or ""
    return name if name in param_vars else None


def _record_param_declarator(node: Node, param_vars: set[str]) -> None:
    if node.type != "variable_declarator" or not _is_route_param_source(node.child_by_field_name("value")):
        return
    name_node = node.child_by_field_name("name")
    if name_node is not None and name_node.type == "identifier" and (name := sp.node_text(name_node)) is not None:
        param_vars.add(name)
    elif name_node is not None and name_node.type == "object_pattern":
        param_vars.update(_destructured_names(name_node))


def _scan_fn_path_joins(
    parsed: sp.ParsedFile, fn: Node, imported_fns: set[str], reported: set[int]
) -> Iterator[Finding]:
    param_vars: set[str] = set()
    joins: list[tuple[Node, str]] = []
    for node in sp.owned_nodes(fn, FUNCTION_KINDS):
        _record_param_declarator(node, param_vars)
        if node.type != "call_expression" or not _is_path_join_call(node, imported_fns):
            continue
        args = [] if (args_node := node.child_by_field_name("arguments")) is None else args_node.named_children
        hit = next((h for a in args if (h := _arg_uses_route_param(a, param_vars)) is not None), None)
        if hit is not None:
            joins.append((node, hit))
    if not joins or _has_script_containment(fn, param_vars):
        return
    for node, hit in joins:
        if sp.line_of(node) not in reported:
            reported.add(sp.line_of(node))
            yield error_finding(
                parsed.path, node, f"unvalidated path join with route parameter '{hit}'; {TRAVERSAL_FIX}"
            )


def scan_script_paths(parsed: sp.ParsedFile) -> Iterator[Finding]:
    if not any(t in parsed.text for t in ("join", "resolve")) or not any(
        t in parsed.text for t in ("params", "query", "req.param")
    ):
        return
    imported_fns, reported = _imported_path_fns(parsed), set[int]()
    for fn in parsed.nodes_of(*FUNCTION_KINDS):
        fn_text = parsed.text_of(fn) or ""
        if "join" not in fn_text and "resolve" not in fn_text:
            continue
        if "params" in fn_text or "query" in fn_text or "req.param" in fn_text:
            yield from _scan_fn_path_joins(parsed, fn, imported_fns, reported)
