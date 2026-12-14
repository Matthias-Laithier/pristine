lazy from tree_sitter import Node

from pristine.syntax import parsing as sp
from pristine.syntax.nodes import ParsedFile

PROP_KINDS = frozenset({"pair", "shorthand_property_identifier", "method_definition"})
IDENT_KINDS = frozenset({"identifier", "shorthand_property_identifier"})
BOUND_WRAPPERS = frozenset({"parenthesized_expression", "member_expression", "non_null_expression", "as_expression"})
PATTERN_CONTAINERS = frozenset(
    {"rest_pattern", "rest_parameter", "object_pattern", "array_pattern", "formal_parameters"}
)
PATTERN_FIELDS = {"required_parameter": "pattern", "optional_parameter": "pattern", "pair_pattern": "value"} | {
    "assignment_pattern": "left",
    "object_assignment_pattern": "left",
}
DOM_EVENT_PROPS = frozenset(
    {"onClick", "onDoubleClick", "onSubmit", "onChange", "onInput", "onFocus", "onBlur", "onKeyDown", "onKeyUp"}
    | {"onKeyPress", "onMouseDown", "onMouseUp", "onMouseEnter", "onMouseLeave", "onPointerDown", "onPointerUp"}
    | {"onTouchStart", "onTouchEnd", "onScroll", "onReset", "onContextMenu", "onDrag", "onDragStart", "onDragEnd"}
    | {"onDrop", "onPaste", "onCopy", "onCut", "onLoad", "onError", "onAnimationEnd", "onTransitionEnd", "onToggle"}
    | {"onClose", "onCancel", "onSelect", "onInvalid", "onWheel"}
)


def _prop_key(parsed: ParsedFile, key_node: Node) -> str | None:
    text = parsed.text_of(key_node)
    if text is None:
        return None
    return text.strip("\"'") if key_node.type == "string" else text


def object_props(parsed: ParsedFile, obj: Node) -> tuple[dict[str, Node], bool]:
    props: dict[str, Node] = {}
    has_spread = False
    for child in obj.named_children:
        if child.type == "spread_element":
            has_spread = True
            continue
        if child.type not in PROP_KINDS:
            continue
        key_node = child.child_by_field_name("key") or child.child_by_field_name("name") or child
        val = child.child_by_field_name("value") if child.type == "pair" else child
        if (key := _prop_key(parsed, key_node)) is not None and val is not None:
            props[key] = val
    return props, has_spread


def pattern_names(parsed: ParsedFile, *roots: Node | None) -> set[str]:
    names: set[str] = set()
    pending = [root for root in roots if root is not None]
    while pending:
        curr = pending.pop()
        if curr.type in {"identifier", "shorthand_property_identifier_pattern"}:
            names.add(parsed.text_of(curr) or "")
        elif (field := PATTERN_FIELDS.get(curr.type)) is not None and (
            child := curr.child_by_field_name(field)
        ) is not None:
            pending.append(child)
        elif curr.type in PATTERN_CONTAINERS and curr.named_child_count:
            pending.extend(curr.named_children)
    names.discard("")
    return names


def _is_callee_root(node: Node) -> bool:
    cur = node
    while cur.parent is not None and cur.parent.type == "member_expression":
        if cur.parent.child_by_field_name("object") != cur:
            break
        cur = cur.parent
    return (
        cur.parent is not None
        and cur.parent.type == "call_expression"
        and cur.parent.child_by_field_name("function") == cur
    )


def refs(parsed: ParsedFile, node: Node, *, skip_callees: bool = False) -> set[str]:
    names: set[str] = set()
    for c in sp.subtree_nodes(node):
        if (
            c.type in IDENT_KINDS
            and (not skip_callees or not _is_callee_root(c))
            and (name := parsed.text_of(c)) is not None
        ):
            names.add(name)
    return names


def bound_names(parsed: ParsedFile, call: Node) -> set[str]:
    holder = call.parent
    while holder is not None and holder.type in BOUND_WRAPPERS:
        holder = holder.parent
    if holder is not None and holder.type == "variable_declarator":
        return pattern_names(parsed, holder.child_by_field_name("name"))
    return set()
