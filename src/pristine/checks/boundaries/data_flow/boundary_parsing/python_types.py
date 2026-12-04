lazy from tree_sitter import Node

from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import node_text, typed_nodes
from pristine.syntax.python_calls import qualified_callee

RAW_DICT_TYPES = frozenset({"dict", "Dict", "Mapping", "MutableMapping"})
CONTAINER_WRAPPERS = frozenset({"Optional", "Union", "Annotated", "list", "List", "Sequence", "Iterable"})
DEPENDENCY_CALLS = frozenset({"Depends", "Security"})
WRAPPER_KINDS = frozenset({"type", "parenthesized_expression", "binary_operator", "union_type"})


def _is_dependency_call(call: Node, bindings: dict[str, str] | None) -> bool:
    callee = callee_of(call)
    if callee.rsplit(".", 1)[-1] in DEPENDENCY_CALLS:
        return True
    qualified = qualified_callee(callee, bindings) if bindings is not None else None
    return qualified is not None and qualified.rsplit(".", 1)[-1] in DEPENDENCY_CALLS


def is_dependency_param(param: Node, annotation: Node | None, bindings: dict[str, str] | None = None) -> bool:
    default = param.child_by_field_name("value") if param.type == "typed_default_parameter" else None
    if default is not None and default.type == "call" and _is_dependency_call(default, bindings):
        return True
    if annotation is None:
        return False
    if any(_is_dependency_call(call, bindings) for call in typed_nodes(annotation, "call")):
        return True
    text = node_text(annotation) or ""
    return "Depends(" in text or "Security(" in text


def _container_parts(node: Node) -> tuple[str, list[Node]] | None:
    if node.type == "generic_type" and node.named_children:
        head = (node_text(node.named_children[0]) or "").rsplit(".", 1)[-1]
        args = node.named_children[1].named_children if len(node.named_children) > 1 else []
        return head, list(args)
    if node.type == "subscript":
        head = (node_text(node.child_by_field_name("value")) or "").rsplit(".", 1)[-1]
        return head, list(node.children_by_field_name("subscript"))
    return None


def _expand_node(node: Node) -> tuple[bool, list[Node]]:
    if node.type in WRAPPER_KINDS:
        return False, list(node.named_children)
    if (parts := _container_parts(node)) is not None:
        head, args = parts
        if head in RAW_DICT_TYPES:
            return True, []
        return False, list(args[:1] if head == "Annotated" else args if head in CONTAINER_WRAPPERS else ())
    return (node_text(node) or "").rsplit(".", 1)[-1] in RAW_DICT_TYPES, []


def contains_raw_dict(type_node: Node | None) -> bool:
    pending = [] if type_node is None else [type_node]
    while pending:
        is_raw, next_nodes = _expand_node(pending.pop())
        if is_raw:
            return True
        pending.extend(next_nodes)
    return False


def parameter_name_and_type(param: Node) -> tuple[str, Node | None]:
    if param.type == "typed_parameter":
        name_node = next((child for child in param.named_children if child.type == "identifier"), None)
        return node_text(name_node) or "", param.child_by_field_name("type")
    if param.type == "typed_default_parameter":
        return node_text(param.child_by_field_name("name")) or "", param.child_by_field_name("type")
    return "", None
