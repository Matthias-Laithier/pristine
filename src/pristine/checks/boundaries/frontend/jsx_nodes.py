lazy from tree_sitter import Node

from pristine.syntax.parsing import node_text

JSX_OPENING_KINDS = ("jsx_opening_element", "jsx_self_closing_element")
HOC_WRAPPERS = frozenset({"memo", "React.memo", "forwardRef", "React.forwardRef"})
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


def non_comment_children(node: Node) -> list[Node]:
    return [child for child in node.named_children if child.type != "comment"]


def _hoc_call_node(holder: Node, arg: Node) -> Node | None:
    if holder.type != "arguments" or holder.parent is None or holder.parent.type != "call_expression":
        return None
    args = non_comment_children(holder)
    if not args or args[0] != arg:
        return None
    callee = "".join((node_text(holder.parent.child_by_field_name("function")) or "").split())
    return holder.parent if callee in HOC_WRAPPERS else None


def unwrap_hoc_holder(node: Node) -> Node | None:
    current, holder = node, node.parent
    while holder is not None:
        if holder.type == "parenthesized_expression":
            current, holder = holder, holder.parent
        elif (wrapped := _hoc_call_node(holder, current)) is not None:
            current, holder = wrapped, wrapped.parent
        else:
            return holder
    return None


def tag_name(element: Node) -> str:
    children = non_comment_children(element)
    return (node_text(children[0]) or "") if children else ""


def _is_spread_expression(node: Node) -> bool:
    return node.type == "jsx_expression" and any(inner.type == "spread_element" for inner in node.named_children)


def has_spread_props(element: Node) -> bool:
    return any(_is_spread_expression(child) for child in non_comment_children(element)[1:])


def jsx_attributes(element: Node) -> dict[str, Node | None]:
    attributes: dict[str, Node | None] = {}
    for child in non_comment_children(element)[1:]:
        if child.type != "jsx_attribute":
            continue
        parts = non_comment_children(child)
        if not parts:
            continue
        name = node_text(parts[0])
        if name is not None:
            attributes[name] = parts[1] if len(parts) > 1 else None
    return attributes
