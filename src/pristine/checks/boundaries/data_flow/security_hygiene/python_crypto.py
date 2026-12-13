from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.security_hygiene.patterns import (
    error_finding,
    is_comparison_secret_name,
    is_random_secret_context,
    is_rotation_compare_name,
)
from pristine.reports.findings import Finding
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, function_name, node_text
from pristine.syntax.python_calls import qualified_callee
from pristine.syntax.python_scopes import ancestors
from pristine.syntax.python_strings import is_constant_string

MIN_TWO = 2
EQ_OPS = frozenset({"==", "!="})
TRIVIAL_LITERAL_KINDS = frozenset({"none", "true", "false", "integer", "float"})
PYTHON_RANDOM_CALLS = frozenset(
    {f"random.{m}" for m in ("choice", "choices", "randint", "randrange", "randbytes", "getrandbits", "random")}
)
COMPARE_FIX = "use hmac.compare_digest() for constant-time secret comparison"
RANDOM_FIX = "use the secrets module instead of random for security-sensitive values"


def _leaf_name(node: Node) -> str:
    if node.type == "identifier":
        return node_text(node) or ""
    if node.type == "attribute":
        return node_text(node.child_by_field_name("attribute")) or ""
    return ""


def _secret_operand_name(node: Node) -> str | None:
    if (leaf := _leaf_name(node)) and is_comparison_secret_name(leaf):
        return (node_text(node) or leaf) if node.type == "attribute" else leaf
    return None


def _is_trivial_py_operand(node: Node) -> bool:
    return node.type in TRIVIAL_LITERAL_KINDS or (is_constant_string(node) and not (node_text(node) or "").strip("'\""))


def _has_eq_op(node: Node) -> bool:
    return any(not child.is_named and child.type in EQ_OPS for child in node.children)


def _py_comparison_findings(parsed: ParsedFile) -> Iterator[Finding]:
    for node in parsed.nodes_of("comparison_operator"):
        named = node.named_children
        if len(named) < MIN_TWO or not _has_eq_op(node):
            continue
        left, right = named[0], named[-1]
        if _is_trivial_py_operand(left) or _is_trivial_py_operand(right):
            continue
        if is_rotation_compare_name(_leaf_name(left)) or is_rotation_compare_name(_leaf_name(right)):
            continue
        if (secret := _secret_operand_name(left) or _secret_operand_name(right)) is not None:
            yield error_finding(parsed.path, node, f"non-constant-time comparison on '{secret}'; {COMPARE_FIX}")


def _random_target_context(call: Node) -> str | None:
    for parent in ancestors(call):
        if parent.type == "function_definition":
            name = function_name(parent)
            return name if is_random_secret_context(name) else None
        left = parent.child_by_field_name("left") if parent.type == "assignment" else None
        if (target := (node_text(left) or "").rsplit(".", 1)[-1]) and is_random_secret_context(target):
            return target
    return None


def _py_random_findings(parsed: ParsedFile, bindings: dict[str, str]) -> Iterator[Finding]:
    for call in parsed.nodes_of("call"):
        qualified = qualified_callee(callee := callee_of(call), bindings) or callee
        if qualified in PYTHON_RANDOM_CALLS and (context := _random_target_context(call)) is not None:
            yield error_finding(
                parsed.path, call, f"uses non-cryptographic '{qualified}()' for '{context}'; {RANDOM_FIX}"
            )


def scan_python_crypto(parsed: ParsedFile, bindings: dict[str, str]) -> Iterator[Finding]:
    yield from _py_comparison_findings(parsed)
    if "random" in parsed.text or any(v.startswith("random.") for v in bindings.values()):
        yield from _py_random_findings(parsed, bindings)
