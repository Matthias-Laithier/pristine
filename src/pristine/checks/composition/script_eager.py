lazy from tree_sitter import Node

from pristine.syntax.parsing import node_text

CLASS_KINDS = frozenset({"class_declaration", "abstract_class_declaration", "class"})
FIELD_KINDS = frozenset({"public_field_definition", "field_definition"})
MEMBER_KINDS = FIELD_KINDS | {"method_definition"}


def eager_children(node: Node) -> list[Node] | None:
    if node.type in CLASS_KINDS:
        return [child for child in node.named_children if child.type in {"class_heritage", "class_body", "decorator"}]
    if node.type not in MEMBER_KINDS:
        return None
    name = node.child_by_field_name("name")
    children = [name] if name is not None and name.type == "computed_property_name" else []
    children.extend(child for child in node.named_children if child.type == "decorator")
    value = node.child_by_field_name("value")
    if node.type in FIELD_KINDS and any(child.type == "static" for child in node.children) and value is not None:
        children.append(value)
    return children


def _destructure_key(child: Node) -> str | None:
    if child.type == "shorthand_property_identifier_pattern":
        return node_text(child)
    if child.type == "object_assignment_pattern":
        return node_text(child.child_by_field_name("left"))
    return node_text(child.child_by_field_name("key")) if child.type == "pair_pattern" else None


def is_exempt_env_destructure(node: Node) -> bool:
    pattern = node.child_by_field_name("name")
    if pattern is None or pattern.type != "object_pattern" or not pattern.named_children:
        return False
    keys = [_destructure_key(child) for child in pattern.named_children]
    return all(key is not None and (key == "NODE_ENV" or key.startswith("NEXT_PUBLIC_")) for key in keys)
