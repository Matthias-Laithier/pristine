lazy from tree_sitter import Node

from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import node_text

RAW_DICT_TYPES = frozenset({"dict", "Dict", "Mapping", "MutableMapping"})
CONTAINER_WRAPPERS = frozenset({"Optional", "Union", "Annotated", "list", "List", "Sequence", "Iterable"})
DEPENDENCY_CALLS = frozenset({"Depends", "Security"})


def is_dependency_param(param: Node, annotation: Node | None) -> bool:
    default = param.child_by_field_name("value") if param.type == "typed_default_parameter" else None
    if default is not None and default.type == "call" and callee_of(default).rsplit(".", 1)[-1] in DEPENDENCY_CALLS:
        return True
    text = "" if annotation is None else (node_text(annotation) or "")
    return "Depends(" in text or "Security(" in text


def _generic_contains_raw_dict(inner: Node) -> bool:
    head = (node_text(inner.named_children[0]) or "").rsplit(".", 1)[-1]
    if head in RAW_DICT_TYPES:
        return True
    if head not in CONTAINER_WRAPPERS or len(inner.named_children) <= 1:
        return False
    args = inner.named_children[1].named_children
    return any(contains_raw_dict(arg) for arg in (args[:1] if head == "Annotated" else args))


def contains_raw_dict(type_node: Node | None) -> bool:
    if type_node is None:
        return False
    inner = type_node.named_children[0] if type_node.type == "type" and type_node.named_children else type_node
    if inner.type in {"binary_operator", "union_type"}:
        return any(contains_raw_dict(child) for child in inner.named_children)
    if inner.type == "generic_type" and inner.named_children:
        return _generic_contains_raw_dict(inner)
    return (node_text(inner) or "").rsplit(".", 1)[-1] in RAW_DICT_TYPES


def parameter_name_and_type(param: Node) -> tuple[str, Node | None]:
    if param.type == "typed_parameter":
        name_node = next((child for child in param.named_children if child.type == "identifier"), None)
        return node_text(name_node) or "", param.child_by_field_name("type")
    if param.type == "typed_default_parameter":
        return node_text(param.child_by_field_name("name")) or "", param.child_by_field_name("type")
    return "", None
