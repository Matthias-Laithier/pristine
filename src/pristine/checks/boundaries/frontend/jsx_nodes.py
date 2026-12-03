lazy from tree_sitter import Node

from pristine.syntax.parsing import node_text

JSX_OPENING_KINDS = ("jsx_opening_element", "jsx_self_closing_element")


def tag_name(element: Node) -> str:
    if not element.named_children:
        return ""
    return node_text(element.named_children[0]) or ""


def _is_spread_expression(node: Node) -> bool:
    return node.type == "jsx_expression" and any(inner.type == "spread_element" for inner in node.named_children)


def has_spread_props(element: Node) -> bool:
    return any(_is_spread_expression(child) for child in element.named_children[1:])


def jsx_attributes(element: Node) -> dict[str, Node | None]:
    attributes: dict[str, Node | None] = {}
    for child in element.named_children[1:]:
        if child.type != "jsx_attribute" or not child.named_children:
            continue
        name = node_text(child.named_children[0])
        if name is not None:
            value = child.named_children[1] if len(child.named_children) > 1 else None
            attributes[name] = value
    return attributes
