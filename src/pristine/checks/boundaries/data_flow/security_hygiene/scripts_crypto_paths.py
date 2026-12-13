from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.security_hygiene.patterns import (
    error_finding,
    is_browser_client_file,
    is_comparison_secret_name,
    is_random_secret_context,
    is_rotation_compare_name,
)
from pristine.clients.literals import string_content
from pristine.reports.findings import Finding
from pristine.syntax import parsing as sp
from pristine.syntax.calls import callee_of
from pristine.syntax.nodes import FUNCTION_KINDS
from pristine.syntax.python_scopes import ancestors

SCRIPT_EQ_OPS = frozenset({"===", "!==", "==", "!="})
TRIVIAL_SCRIPT_KINDS = frozenset({"null", "undefined", "true", "false", "number"})
ROUTE_PARAM_OBJECTS = frozenset({"req.params", "req.query", "request.params", "request.query", "params"})
ROUTE_PARAM_CALLS = frozenset({"c.req.param", "c.req.query", "ctx.req.param", "ctx.req.query"})
PATH_MODULE_SPECIFIERS, PATH_JOIN_METHODS = frozenset({"path", "node:path"}), frozenset({"join", "resolve"})
COMPARE_FIX = "use crypto.timingSafeEqual() for constant-time secret comparison"
RANDOM_FIX = "use crypto.randomBytes() or crypto.randomUUID() instead of Math.random() for security-sensitive values"
TRAVERSAL_FIX = "resolve the path and verify containment with startsWith(), path.relative(), or path.isAbsolute()"


def _script_leaf_name(node: Node) -> str:
    if node.type == "identifier":
        return sp.node_text(node) or ""
    if node.type == "member_expression":
        return sp.node_text(node.child_by_field_name("property")) or ""
    return ""


def _script_secret_operand(node: Node) -> str | None:
    if (leaf := _script_leaf_name(node)) and is_comparison_secret_name(leaf):
        return (sp.node_text(node) or leaf) if node.type == "member_expression" else leaf
    return None


def _is_trivial_script_operand(node: Node) -> bool:
    if node.type in TRIVIAL_SCRIPT_KINDS or node.type == "unary_expression":
        return True
    if node.type == "identifier":
        return (sp.node_text(node) or "") == "undefined"
    return node.type == "string" and (content := string_content(node)) is not None and not content


def _script_comparison_findings(parsed: sp.ParsedFile) -> Iterator[Finding]:
    for expr in parsed.nodes_of("binary_expression"):
        if sp.node_text(expr.child_by_field_name("operator")) not in SCRIPT_EQ_OPS:
            continue
        left, right = expr.child_by_field_name("left"), expr.child_by_field_name("right")
        if left is None or right is None or _is_trivial_script_operand(left) or _is_trivial_script_operand(right):
            continue
        if is_rotation_compare_name(_script_leaf_name(left)) or is_rotation_compare_name(_script_leaf_name(right)):
            continue
        if (secret := _script_secret_operand(left) or _script_secret_operand(right)) is not None:
            yield error_finding(parsed.path, expr, f"non-constant-time comparison on '{secret}'; {COMPARE_FIX}")


def _script_random_context(call: Node) -> str | None:
    for parent in ancestors(call):
        if parent.type in FUNCTION_KINDS:
            name = sp.script_function_name(parent) or sp.function_name(parent)
            return name if is_random_secret_context(name) else None
        field = (
            "name" if parent.type == "variable_declarator" else "left" if parent.type == "assignment_expression" else ""
        )
        target = (sp.node_text(parent.child_by_field_name(field)) or "").rsplit(".", 1)[-1] if field else ""
        if target and is_random_secret_context(target):
            return target
    return None


def _script_random_findings(parsed: sp.ParsedFile) -> Iterator[Finding]:
    for call in parsed.nodes_of("call_expression"):
        if callee_of(call) == "Math.random" and (context := _script_random_context(call)) is not None:
            yield error_finding(parsed.path, call, f"uses Math.random() for '{context}'; {RANDOM_FIX}")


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


def _has_script_containment(fn_text: str) -> bool:
    return "startsWith" in fn_text or "relative(" in fn_text or "isAbsolute(" in fn_text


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
    for node in sp.owned_nodes(fn, FUNCTION_KINDS):
        _record_param_declarator(node, param_vars)
        if node.type != "call_expression" or not _is_path_join_call(node, imported_fns):
            continue
        args = [] if (args_node := node.child_by_field_name("arguments")) is None else args_node.named_children
        hit = next((h for a in args if (h := _arg_uses_route_param(a, param_vars)) is not None), None)
        if hit is not None and sp.line_of(node) not in reported:
            reported.add(sp.line_of(node))
            yield error_finding(
                parsed.path, node, f"unvalidated path join with route parameter '{hit}'; {TRAVERSAL_FIX}"
            )


def _script_path_traversal_findings(parsed: sp.ParsedFile) -> Iterator[Finding]:
    imported_fns, reported = _imported_path_fns(parsed), set[int]()
    for fn in parsed.nodes_of(*FUNCTION_KINDS):
        fn_text = parsed.text_of(fn) or ""
        if ("join" not in fn_text and "resolve" not in fn_text) or _has_script_containment(fn_text):
            continue
        if "params" in fn_text or "query" in fn_text or "req.param" in fn_text:
            yield from _scan_fn_path_joins(parsed, fn, imported_fns, reported)


def scan_script_crypto_and_paths(parsed: sp.ParsedFile) -> Iterator[Finding]:
    if not is_browser_client_file(parsed):
        yield from _script_comparison_findings(parsed)
    if "Math.random" in parsed.text:
        yield from _script_random_findings(parsed)
    if any(t in parsed.text for t in ("join", "resolve")) and any(
        t in parsed.text for t in ("params", "query", "req.param")
    ):
        yield from _script_path_traversal_findings(parsed)
