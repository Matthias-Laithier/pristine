from collections.abc import Callable
from dataclasses import dataclass

lazy from tree_sitter import Node

from pristine.syntax.nodes import SyntaxNode
from pristine.syntax.parsing import node_text

STRING_KINDS = frozenset({"string", "concatenated_string"})
FORMAT_METHOD = "format"


@dataclass(frozen=True)
class BuiltString:
    method: str
    template: SyntaxNode
    values: list[SyntaxNode]


def built_string(node: Node) -> BuiltString | None:
    reader = _READERS.get(node.type)
    return None if reader is None else reader(node)


def interpolations(node: Node) -> list[Node]:
    if node.type == "concatenated_string":
        return [inner for part in node.named_children for inner in interpolations(part)]
    if node.type != "string" or not node.named_child_count:
        return []
    expressions = (child.child_by_field_name("expression") for child in node.named_children)
    return [expression for expression in expressions if expression is not None]


def is_constant_string(node: Node) -> bool:
    return node.type in STRING_KINDS and not interpolations(node)


def interpolated_string(node: Node) -> BuiltString | None:
    values = interpolations(node)
    return BuiltString("an f-string", node, values) if values else None


def format_call(node: Node) -> BuiltString | None:
    function = node.child_by_field_name("function")
    arguments = node.child_by_field_name("arguments")
    if function is None or arguments is None or node_text(function.child_by_field_name("attribute")) != FORMAT_METHOD:
        return None
    receiver = function.child_by_field_name("object")
    if receiver is None or receiver.type not in STRING_KINDS:
        return None
    values = [argument.child_by_field_name("value") or argument for argument in arguments.named_children]
    return BuiltString("str.format", receiver, values)


def _concatenation_values(pieces: list[Node]) -> list[Node] | None:
    has_string = False
    all_constant = True
    values: list[Node] = []
    for piece in pieces:
        if piece.type not in STRING_KINDS:
            all_constant = False
            values.append(piece)
            continue
        has_string = True
        inner = interpolations(piece)
        all_constant = all_constant and not inner
        values.extend(inner or [piece])
    return None if all_constant or not has_string else values


def operator_string(node: Node) -> BuiltString | None:
    operator = node_text(node.child_by_field_name("operator"))
    if operator == "%":
        left, right = node.child_by_field_name("left"), node.child_by_field_name("right")
        if left is not None and right is not None and left.type in STRING_KINDS:
            return BuiltString("%-formatting", left, formatted_values(right))
        return None
    if operator != "+":
        return None
    pieces = operands(node)
    values = _concatenation_values(pieces)
    return None if values is None else BuiltString("string concatenation", pieces[0], values)


_READERS: dict[str, Callable[[Node], BuiltString | None]] = {
    "string": interpolated_string,
    "concatenated_string": interpolated_string,
    "call": format_call,
    "binary_operator": operator_string,
}


def operands(node: Node) -> list[Node]:
    parts: list[Node] = []
    current = node
    while current.type == "binary_operator":
        left, right = current.child_by_field_name("left"), current.child_by_field_name("right")
        if left is None or right is None or node_text(current.child_by_field_name("operator")) != "+":
            break
        parts.append(right)
        current = left
    parts.append(current)
    parts.reverse()
    return parts


def formatted_values(node: Node) -> list[Node]:
    if node.type == "tuple":
        return node.named_children
    if node.type == "dictionary":
        return [pair.child_by_field_name("value") or pair for pair in node.named_children]
    return [node]
