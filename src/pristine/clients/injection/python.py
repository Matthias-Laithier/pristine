from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.clients.injection.matching import RECEIVER, InjectedClient, called_injections, dotted_path
from pristine.clients.libraries import PYTHON_ENTRY_POINTS
from pristine.syntax.parsing import ParsedFile, line_of, node_text, owned_nodes, typed_nodes
from pristine.syntax.python_calls import import_bindings, qualified_callee
from pristine.syntax.python_scopes import (
    CLASS_KIND,
    ancestors,
    enclosing_functions,
    is_method,
    own_nodes,
    receiver_name,
)

PARAMETER_KINDS = frozenset({"typed_parameter", "typed_default_parameter"})
WRAPPER_KINDS = frozenset(
    {"type", "binary_operator", "union_type", "parenthesized_expression", "type_parameter", "type_parameters"}
)
GENERIC_KIND = "generic_type"
OPTIONAL_OR_UNION = frozenset({"typing.Optional", "typing.Union"})
CLASS_STOP = frozenset({CLASS_KIND})
PYTHON_ENTRY_PREFIXES = frozenset(
    ".".join(parts[:end])
    for entry in PYTHON_ENTRY_POINTS
    for parts in (entry.split("."),)
    for end in range(1, len(parts) + 1)
)


class PythonInjections:
    def __init__(self, source: Node | ParsedFile) -> None:
        self.bindings = import_bindings(source)
        self.has_candidates = not PYTHON_ENTRY_PREFIXES.isdisjoint(self.bindings.values())

    def _generic_args(self, node: Node) -> list[Node] | None:
        if node.type == GENERIC_KIND and node.named_child_count:
            children = node.named_children
            head = qualified_callee(node_text(children[0]) or "", self.bindings)
            return children[1:] if head in OPTIONAL_OR_UNION else None
        if node.type == "subscript":
            head = qualified_callee(node_text(node.child_by_field_name("value")) or "", self.bindings)
            return list(node.children_by_field_name("subscript")) if head in OPTIONAL_OR_UNION else None
        return None

    def members(self, annotation: Node) -> list[Node]:
        found: list[Node] = []
        pending = [annotation]
        while pending:
            current = pending.pop()
            if current.type in WRAPPER_KINDS:
                pending.extend(reversed(current.named_children))
            elif (children := self._generic_args(current)) is not None:
                pending.extend(reversed(children))
            else:
                found.append(current)
        return found

    def entry_point(self, annotation: Node | None) -> str | None:
        if annotation is None:
            return None
        names = (qualified_callee(node_text(member) or "", self.bindings) for member in self.members(annotation))
        return next((name for name in names if name in PYTHON_ENTRY_POINTS), None)

    def parameters(self, parameter: Node) -> Iterator[InjectedClient]:
        entry_point = self.entry_point(parameter.child_by_field_name("type"))
        if entry_point is None:
            return
        name = parameter.child_by_field_name("name") or next(iter(parameter.named_children), None)
        function = parameter.parent.parent if parameter.parent is not None else None
        if function is None or name is None or name.type != "identifier":
            return
        param_name = node_text(name) or ""
        yield InjectedClient(function, (param_name,), entry_point, line_of(parameter))
        stores = receiver_stores(function)
        stored = ((owner, attribute) for owner, attribute, value in stores if node_text(value) == param_name)
        yield from (InjectedClient(owner, (RECEIVER, attr), entry_point, line_of(parameter)) for owner, attr in stored)

    def attributes(self, assignment: Node) -> Iterator[InjectedClient]:
        entry_point = self.entry_point(assignment.child_by_field_name("type"))
        if entry_point is None:
            return
        attribute = attribute_target(assignment)
        if attribute is not None:
            yield InjectedClient(attribute[0], (RECEIVER, attribute[1]), entry_point, line_of(assignment))

    def injections(self, source: Node | ParsedFile) -> Iterator[InjectedClient]:
        if not self.has_candidates:
            return
        for node in typed_nodes(source, *PARAMETER_KINDS, "assignment"):
            if node.type in PARAMETER_KINDS:
                yield from self.parameters(node)
            else:
                yield from self.attributes(node)


def owning_class(node: Node) -> Node | None:
    return next((ancestor for ancestor in ancestors(node) if ancestor.type == CLASS_KIND), None)


def receiver_attribute(target: Node | None, function: Node) -> str | None:
    receiver = None if target is None else target.child_by_field_name("object")
    if target is None or target.type != "attribute" or receiver is None:
        return None
    return (
        node_text(target.child_by_field_name("attribute")) if node_text(receiver) == receiver_name(function) else None
    )


def receiver_stores(function: Node) -> Iterator[tuple[Node, str, Node | None]]:
    owner = owning_class(function) if is_method(function) else None
    assignments = (node for node in own_nodes(function) if node.type == "assignment") if owner is not None else ()
    for assignment in assignments:
        attribute = receiver_attribute(assignment.child_by_field_name("left"), function)
        if owner is not None and attribute is not None:
            yield owner, attribute, assignment.child_by_field_name("right")


def attribute_target(assignment: Node) -> tuple[Node, str] | None:
    left = assignment.child_by_field_name("left")
    function = next(enclosing_functions(assignment), None)
    if function is not None:
        attribute = receiver_attribute(left, function)
        owner = owning_class(function) if is_method(function) else None
        return None if attribute is None or owner is None else (owner, attribute)
    block = assignment.parent
    owner = block.parent if block is not None and block.type == "block" else None
    is_field = owner is not None and owner.type == CLASS_KIND and left is not None and left.type == "identifier"
    return (owner, node_text(left) or "") if is_field else None


def _memoized_receiver(function: Node | None, cache: dict[int, str | None]) -> str | None:
    if function is None:
        return None
    if function.id not in cache:
        cache[function.id] = receiver_name(function)
    return cache[function.id]


def callee_paths(scope: Node) -> set[tuple[str, ...]]:
    paths: set[tuple[str, ...]] = set()
    receivers: dict[int, str | None] = {}
    for node in owned_nodes(scope, CLASS_STOP):
        if node.type != "call":
            continue
        path = dotted_path(node.child_by_field_name("function"))
        if path is None:
            continue
        function = next(enclosing_functions(node), None)
        if path[0] == _memoized_receiver(function, receivers):
            path = (RECEIVER, *path[1:])
        paths.add(path)
    return paths


def python_injected_clients(source: Node | ParsedFile) -> Iterator[tuple[str, int]]:
    return called_injections(PythonInjections(source).injections(source), callee_paths)
