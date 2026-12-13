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
COMPARE_FIX = "use crypto.timingSafeEqual() for constant-time secret comparison"
RANDOM_FIX = "use crypto.randomBytes() or crypto.randomUUID() instead of Math.random() for security-sensitive values"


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


def scan_script_crypto(parsed: sp.ParsedFile) -> Iterator[Finding]:
    if not is_browser_client_file(parsed):
        yield from _script_comparison_findings(parsed)
    if "Math.random" in parsed.text:
        yield from _script_random_findings(parsed)
