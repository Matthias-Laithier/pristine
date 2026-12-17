import ast
from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.syntax.nodes import COMPREHENSION_KINDS, NESTED_SCOPE_KINDS
from pristine.syntax.parsing import node_text, typed_nodes
from pristine.syntax.python_calls import local_name
from pristine.syntax.python_scopes import ancestors, own_nodes, parameters

type Bindings = dict[str, Node | None]
type Scopes = dict[Node, Bindings]
BOUNDARIES = NESTED_SCOPE_KINDS | COMPREHENSION_KINDS
TARGETS = frozenset({"assignment", "augmented_assignment", "for_statement", "for_in_clause"})
MAX_DEPTH = 12
MAX_LENGTH = 1_000_000


def _writes(node: Node, body: Node | None) -> Iterator[tuple[str, Node | None]]:
    if node.type in TARGETS:
        yield from _assignment(node, body)
    elif node.type in {"named_expression", "function_definition", "class_definition"}:
        yield node_text(node.child_by_field_name("name")) or "", None
    elif node.type in {"import_statement", "import_from_statement"}:
        yield from ((local_name(name), None) for name in node.children_by_field_name("name"))
    elif node.type in {"as_pattern_target", "global_statement", "nonlocal_statement", "delete_statement"}:
        yield from ((node_text(name) or "", None) for name in typed_nodes(node, "identifier"))


def _assignment(node: Node, body: Node | None) -> Iterator[tuple[str, Node | None]]:
    left = node.child_by_field_name("left")
    if left is None or left.type in {"attribute", "subscript"}:
        return
    if left.type != "identifier":
        yield from ((node_text(name) or "", None) for name in typed_nodes(left, "identifier"))
        return
    stmt = node.parent
    if stmt is not None and stmt.type == "expression_statement":
        stmt = stmt.parent
    direct = node.type == "assignment" and stmt == body
    yield node_text(left) or "", node.child_by_field_name("right") if direct else None


def _bindings(scope: Node) -> Bindings:
    result: Bindings = {name: None for name in parameters(scope)}
    body = scope if scope.type == "module" else scope.child_by_field_name("body")
    for node in own_nodes(scope, BOUNDARIES):
        for name, value in _writes(node, body):
            result[name] = None if name in result else value
    return result


def _lookup(node: Node, scopes: Scopes) -> Node | None:
    name = node_text(node) or ""
    for scope in ancestors(node):
        if scope.type not in BOUNDARIES and scope.type != "module":
            continue
        if scope.type in {"class_definition", "lambda"}:
            return None
        if scope not in scopes:
            scopes[scope] = _bindings(scope)
        if name in scopes[scope]:
            value = scopes[scope][name]
            return value if value is not None and value.end_byte <= node.start_byte else None
    return None


def _literal(node: Node) -> str | None:
    try:
        value = ast.literal_eval("(" + (node_text(node) or "") + ")")
        if isinstance(value, bytes):
            return value.decode()
        return value if isinstance(value, str) else None
    except SyntaxError, ValueError:
        return None


def _stripped(node: Node, scopes: Scopes, depth: int) -> str | None:
    method = node.child_by_field_name("function")
    args = node.child_by_field_name("arguments")
    if method is None or args is None or args.named_child_count:
        return None
    if node_text(method.child_by_field_name("attribute")) != "strip":
        return None
    value = static_string(method.child_by_field_name("object"), scopes, depth + 1)
    return value.strip() if value is not None else None


def static_string(node: Node | None, scopes: Scopes, depth: int = 0) -> str | None:
    if node is None or depth >= MAX_DEPTH:
        return None
    if node.type == "identifier":
        return static_string(_lookup(node, scopes), scopes, depth + 1)
    if node.type == "parenthesized_expression" and node.named_child_count == 1:
        return static_string(node.named_child(0), scopes, depth + 1)
    if node.type in {"string", "concatenated_string"}:
        return _literal(node)
    if node.type == "binary_operator" and node_text(node.child_by_field_name("operator")) == "+":
        left = static_string(node.child_by_field_name("left"), scopes, depth + 1)
        right = static_string(node.child_by_field_name("right"), scopes, depth + 1)
        if left is not None and right is not None and len(left) + len(right) <= MAX_LENGTH:
            return left + right
    return _stripped(node, scopes, depth) if node.type == "call" else None
