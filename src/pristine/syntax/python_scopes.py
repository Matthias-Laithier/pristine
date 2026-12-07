from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.syntax.nodes import NESTED_SCOPE_KINDS
from pristine.syntax.parsing import ParsedFile, all_nodes, node_text, typed_nodes

FUNCTION_KIND = "function_definition"
CLASS_KIND = "class_definition"
DECORATED_KIND = "decorated_definition"
ASSIGNMENT_KIND = "assignment"
RETURN_KIND = "return_statement"
SPLATS = frozenset({"list_splat_pattern", "dictionary_splat_pattern"})


def module_root(node: Node) -> Node:
    root = node
    while (parent := root.parent) is not None:
        root = parent
    return root


def ancestors(node: Node) -> Iterator[Node]:
    ancestor = node.parent
    while ancestor is not None:
        yield ancestor
        ancestor = ancestor.parent


def enclosing_functions(node: Node) -> Iterator[Node]:
    ancestor = node.parent
    while ancestor is not None:
        if ancestor.type == FUNCTION_KIND:
            yield ancestor
        ancestor = ancestor.parent


def enclosing_scope(node: Node) -> Node:
    ancestor = node.parent
    while ancestor is not None and ancestor.type not in NESTED_SCOPE_KINDS and ancestor.parent is not None:
        ancestor = ancestor.parent
    return node if ancestor is None else ancestor


def own_nodes(
    scope: Node, boundaries: frozenset[str] = NESTED_SCOPE_KINDS, *, kinds: frozenset[str] | None = None
) -> Iterator[Node]:
    if not scope.named_child_count:
        return
    pending = scope.named_children
    pending.reverse()
    pop, append, extend = pending.pop, pending.append, pending.extend
    while pending:
        node = pop()
        kind = node.type
        if kinds is None or kind in kinds:
            yield node
        if kind in boundaries:
            continue
        count = node.named_child_count
        if count == 1 and (child := node.named_child(0)) is not None:
            append(child)
        elif count > 1:
            children = node.named_children
            children.reverse()
            extend(children)


def _first_identifier(group: Node) -> Node | None:
    if group.type == "identifier":
        return group
    if group.named_child_count and (first := group.named_child(0)) is not None and first.type == "identifier":
        return first
    return next((node for node in all_nodes(group) if node.type == "identifier"), None)


def parameters(function: Node) -> dict[str, Node]:
    declared = function.child_by_field_name("parameters") if function.type == FUNCTION_KIND else None
    groups = [] if declared is None else declared.named_children
    names = ((_first_identifier(group), group) for group in groups)
    return {node_text(name) or "": group for name, group in names if name is not None}


def is_variadic(parameter: Node) -> bool:
    return parameter.type in SPLATS or any(child.type in SPLATS for child in parameter.named_children)


def named_parameters(function: Node) -> dict[str, Node]:
    return {name: group for name, group in parameters(function).items() if not is_variadic(group)}


def parameter_names(function: Node) -> list[str]:
    return list(named_parameters(function))


def all_parameter_names(source: Node | ParsedFile) -> list[str]:
    return [name for node in typed_nodes(source, FUNCTION_KIND) for name in parameter_names(node)]


def is_method(function: Node) -> bool:
    parent = function.parent
    definition = parent if parent is not None and parent.type == DECORATED_KIND else function
    body = definition.parent
    return body is not None and (owner := body.parent) is not None and owner.type == CLASS_KIND


def receiver_name(function: Node) -> str | None:
    if function.type != FUNCTION_KIND or not is_method(function):
        return None
    declared = function.child_by_field_name("parameters")
    if declared is None:
        return None
    for group in declared.named_children:
        if not is_variadic(group) and (name := _first_identifier(group)) is not None:
            return node_text(name) or ""
    return None


def assigned_values(scope: Node, target: str) -> list[Node]:
    assignments = (node for node in own_nodes(scope) if node.type == ASSIGNMENT_KIND)
    pairs = ((node.child_by_field_name("left"), node.child_by_field_name("right")) for node in assignments)
    return [value for left, value in pairs if value is not None and node_text(left) == target]


def defined_function(scope: Node, name: str | None) -> Node | None:
    definitions = (node for node in own_nodes(scope) if node.type == FUNCTION_KIND)
    return next((node for node in definitions if node_text(node.child_by_field_name("name")) == name), None)


def returned_values(definition: Node) -> list[Node | None]:
    returns = (node for node in own_nodes(definition) if node.type == RETURN_KIND)
    return [node.named_children[0] if node.named_children else None for node in returns]
