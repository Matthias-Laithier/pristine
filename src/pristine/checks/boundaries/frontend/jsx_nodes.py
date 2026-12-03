lazy from tree_sitter import Node

from pristine.syntax.parsing import node_text

JSX_OPENING_KINDS = ("jsx_opening_element", "jsx_self_closing_element")
TAILWIND_PREFIXES = frozenset(
    {
        "bg",
        "text",
        "border",
        "ring",
        "outline",
        "divide",
        "from",
        "via",
        "to",
        "fill",
        "stroke",
        "accent",
        "caret",
        "decoration",
        "shadow",
        "p",
        "px",
        "py",
        "pt",
        "pr",
        "pb",
        "pl",
        "ps",
        "pe",
        "m",
        "mx",
        "my",
        "mt",
        "mr",
        "mb",
        "ml",
        "ms",
        "me",
        "gap",
        "gap-x",
        "gap-y",
        "space-x",
        "space-y",
        "w",
        "h",
        "size",
        "min-w",
        "max-w",
        "min-h",
        "max-h",
        "top",
        "right",
        "bottom",
        "left",
        "inset",
        "inset-x",
        "inset-y",
        "z",
        "grid-cols",
        "grid-rows",
        "col-span",
        "row-span",
        "rounded",
        "rounded-t",
        "rounded-b",
        "rounded-l",
        "rounded-r",
        "opacity",
        "font",
        "leading",
        "tracking",
        "duration",
        "delay",
        "scale",
        "rotate",
        "translate-x",
        "translate-y",
        "basis",
        "order",
        "columns",
        "aspect",
        "blur",
    }
)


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
