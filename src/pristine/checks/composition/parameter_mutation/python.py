from bisect import bisect_left
from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import ParsedFile, line_of, node_text
from pristine.syntax.python_scopes import FUNCTION_KIND, enclosing_scope, named_parameters, own_nodes

CHECK_ID = "SAFE-11"
RECEIVER_NAMES = frozenset({"self", "cls"})
IN_PLACE_METHODS = frozenset(
    {"append", "extend", "insert", "pop", "remove", "clear", "update", "setdefault"}
    | {"add", "discard", "sort", "reverse"}
)
MUTABLE_COLLECTIONS = frozenset(
    {"list", "dict", "set", "bytearray", "defaultdict", "OrderedDict", "deque"}
    | {"List", "Dict", "Set", "DefaultDict", "Deque", "MutableMapping", "MutableSequence", "MutableSet"}
)
WRITE_KINDS = frozenset({"assignment", "augmented_assignment"})
WRITE_AND_DELETE_KINDS = WRITE_KINDS | {"delete_statement"}
MUTATION_KINDS = WRITE_AND_DELETE_KINDS | {"call"}
BINDING_FIELDS = dict.fromkeys(("assignment", "augmented_assignment", "for_statement", "for_in_clause"), "left") | {
    "named_expression": "name",
    "as_pattern": "alias",
}
SCOPE_DECLARATIONS = frozenset({"global_statement", "nonlocal_statement"})
BINDING_NODE_KINDS = SCOPE_DECLARATIONS | BINDING_FIELDS.keys()
PATTERN_KINDS = frozenset(
    {"pattern_list", "tuple_pattern", "list_pattern", "list_splat_pattern", "as_pattern_target", "tuple", "list"}
    | {"parenthesized_expression"}
)
MESSAGE = (
    "function '{function}' mutates its parameter '{parameter}' in place; return a new value, "
    "or move the change into a method of the object that owns this state"
)


def mutation_finding(path: str, node: Node, function: str, parameter: str) -> Finding:
    return Finding(
        path, line_of(node), CHECK_ID, Severity.WARNING, MESSAGE.format(function=function, parameter=parameter)
    )


def subscript_root(target: Node) -> str | None:
    holder = target
    while holder.type == "subscript" and len(holder.children_by_field_name("subscript")) == 1:
        holder = holder.child_by_field_name("value") or holder
        if holder.type == "identifier":
            return node_text(holder)
    return None


def write_targets(node: Node) -> list[Node]:
    target = (
        node.child_by_field_name("left")
        if node.type in WRITE_KINDS
        else (node.named_children[0] if node.type == "delete_statement" and node.named_children else None)
    )
    return [] if target is None else [target, *target.named_children]


def mutated_name(node: Node, collections: set[str]) -> str | None:
    if node.type != "call":
        return next(filter(None, map(subscript_root, write_targets(node))), None)
    callee = node.child_by_field_name("function")
    if callee is None or callee.type != "attribute":
        return None
    receiver = callee.child_by_field_name("object")
    if (
        receiver is None
        or receiver.type != "identifier"
        or node_text(callee.child_by_field_name("attribute")) not in IN_PLACE_METHODS
    ):
        return None
    name = node_text(receiver)
    return name if name in collections else None


def bound_names(node: Node) -> Iterator[str]:
    if node.type in SCOPE_DECLARATIONS:
        yield from (node_text(name) or "" for name in node.named_children)
    target = node.child_by_field_name(BINDING_FIELDS.get(node.type, ""))
    pending = [] if target is None else [target]
    while pending:
        current = pending.pop()
        if current.type == "identifier":
            yield node_text(current) or ""
        elif current.type in PATTERN_KINDS:
            pending.extend(current.named_children)


def type_name(annotation: Node) -> str | None:
    if annotation.type == "type" and annotation.named_children:
        return type_name(annotation.named_children[0])
    if annotation.type in {"generic_type", "subscript"} and annotation.named_children:
        outer = type_name(annotation.named_children[0])
        return type_name(annotation.named_children[-1]) if outer == "Optional" else outer
    if annotation.type == "union_type":
        named = {type_name(member) for member in annotation.named_children} - {"None"}
        return named.pop() if len(named) == 1 else None
    if annotation.type in {"identifier", "attribute", "none"}:
        return (node_text(annotation) or "").rsplit(".", 1)[-1]
    return None


def first_mutations(definition: Node, indexed: list[Node]) -> dict[str, Node]:
    declared = {name: group for name, group in named_parameters(definition).items() if name not in RECEIVER_NAMES}
    if not declared:
        return {}
    collections = {
        name
        for name, group in declared.items()
        if (ann := group.child_by_field_name("type")) is not None and type_name(ann) in MUTABLE_COLLECTIONS
    }
    first: dict[str, Node] = {}
    start = bisect_left(indexed, definition.start_byte, key=lambda node: node.start_byte)
    end = bisect_left(indexed, definition.end_byte, lo=start, key=lambda node: node.start_byte)
    for node in indexed[start:end]:
        if node.type == "call" and not collections:
            continue
        if (name := mutated_name(node, collections)) in declared and enclosing_scope(node) == definition:
            first.setdefault(name, node)
    if not first:
        return {}
    rebound = {name for node in own_nodes(definition) if node.type in BINDING_NODE_KINDS for name in bound_names(node)}
    return {name: node for name, node in first.items() if name not in rebound}


def callback_names(parsed: ParsedFile) -> set[str]:
    return {
        parsed.text_of(name) or ""
        for name in parsed.nodes_of("identifier")
        if (holder := name.parent) is not None
        and holder.type != FUNCTION_KIND
        and not (holder.type == "call" and holder.child_by_field_name("function") == name)
    }


def check_parameter_mutation(parsed: ParsedFile) -> list[Finding]:
    if parsed.language != "python" or parsed.is_test:
        return []
    functions = [
        (node, name)
        for node in parsed.root.named_children
        if node.type == FUNCTION_KIND
        and not (name := parsed.text_of(node.child_by_field_name("name")) or "").startswith(("test_", "_"))
    ]
    if not functions:
        return []
    kinds = MUTATION_KINDS if any(token in parsed.text for token in IN_PLACE_METHODS) else WRITE_AND_DELETE_KINDS
    indexed = parsed.nodes_of(*kinds)
    candidates = [(name, mutations) for node, name in functions if (mutations := first_mutations(node, indexed))]
    if not candidates:
        return []
    callbacks = callback_names(parsed)
    return [
        mutation_finding(parsed.path, node, function, name)
        for function, mutations in candidates
        if function not in callbacks
        for name, node in sorted(mutations.items(), key=lambda item: item[1].start_byte)
    ]
