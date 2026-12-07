from collections.abc import Callable

lazy from tree_sitter import Node

from pristine.syntax.calls import callee_of
from pristine.syntax.nodes import COMPREHENSION_KINDS
from pristine.syntax.parsing import ParsedFile, all_nodes, node_text
from pristine.syntax.python_calls import import_bindings, imported_names, qualified_callee
from pristine.syntax.python_scopes import (
    assigned_values,
    enclosing_functions,
    module_root,
    named_parameters,
    parameter_names,
    receiver_name,
)

TRANSPARENT_WRAPPERS = frozenset({"enumerate", "sorted", "reversed", "list", "tuple", "set"})
LOOP_CLAUSE_KINDS = frozenset({"for_statement", "for_in_clause"})
MAPPING_VIEWS = frozenset({"items", "keys", "values"})
TIMEOUT_ARGUMENTS = frozenset(
    {"timeout", "deadline", "connect_timeout", "read_timeout", "write_timeout", "pool_timeout"}
)


def is_size_type(annotation: Node | None) -> bool:
    declared = annotation.named_children[0] if annotation and annotation.named_children else None
    if declared is None or declared.type != "generic_type":
        return declared is not None and node_text(declared) == "int"
    holder = declared.named_children[0] if declared.named_children else None
    args = declared.named_children[-1].named_children if len(declared.named_children) > 1 else ()
    return (
        holder is not None
        and node_text(holder) in {"Annotated", "typing.Annotated"}
        and bool(args)
        and is_size_type(args[0])
    )


def is_size(value: Node) -> bool:
    if value.type == "integer":
        return True
    if value.type == "call":
        return callee_of(value) in {"min", "max"} and passes_size(value)
    if value.type != "identifier":
        return False
    name = node_text(value) or ""
    param = next((p[name] for fn in enclosing_functions(value) if name in (p := named_parameters(fn))), None)
    if param is not None:
        default = param.child_by_field_name("value")
        return is_size_type(param.child_by_field_name("type")) or (default is not None and default.type == "integer")
    module_values = assigned_values(module_root(value), name)
    return bool(module_values) and all(item.type == "integer" for item in module_values)


def passes_size(call: Node) -> bool:
    args = call.child_by_field_name("arguments")
    return args is not None and any(
        is_size(v.child_by_field_name("value") or v)
        for v in args.named_children
        if node_text(v.child_by_field_name("name")) not in TIMEOUT_ARGUMENTS
    )


def collection_of(iterable: Node) -> Node:
    if iterable.type != "call" or callee_of(iterable) not in TRANSPARENT_WRAPPERS:
        return iterable
    args = iterable.child_by_field_name("arguments")
    return collection_of(args.named_children[0]) if args and args.named_children else iterable


def loop_iterables(loop: Node) -> list[Node]:
    if loop.type == "call":
        args = loop.child_by_field_name("arguments")
        return [] if args is None else args.named_children[1:]
    clauses = [loop] if loop.type == "for_statement" else loop.named_children
    return [it for c in clauses if c.type in LOOP_CLAUSE_KINDS and (it := c.child_by_field_name("right")) is not None]


def loop_variables(loop: Node) -> set[str]:
    clauses = [loop] if loop.type == "for_statement" else loop.named_children
    return {
        node_text(child) or ""
        for c in clauses
        if c.type in LOOP_CLAUSE_KINDS and (target := c.child_by_field_name("left")) is not None
        for child in all_nodes(target)
        if child.type == "identifier"
    }


def is_data(node: Node | None, parsed: ParsedFile) -> bool:
    collection = None if node is None else collection_of(node)
    rule = None if collection is None else _DATA_RULES.get(collection.type)
    return collection is not None and rule is not None and rule(collection, parsed)


def is_awaited_load(node: Node, parsed: ParsedFile) -> bool:
    awaited = node.named_children[0] if node.named_children else None
    if awaited is None or awaited.type != "call":
        return False
    if qualified_callee(callee_of(awaited), import_bindings(parsed)) == "asyncio.gather":
        args = awaited.child_by_field_name("arguments")
        loops = (
            s.named_children[0]
            for s in (() if args is None else args.named_children)
            if s.type == "list_splat" and s.named_children
        )
        return any(is_data(it, parsed) for loop in loops for it in loop_iterables(loop))
    fn = awaited.child_by_field_name("function")
    if fn is not None and fn.type == "identifier":
        return parsed.text_of(fn) in imported_names(parsed) and not passes_size(awaited)
    recv = fn.child_by_field_name("object") if fn and fn.type == "attribute" else None
    if recv is None:
        return False
    name = parsed.text_of(recv) if recv.type == "identifier" else None
    return (name is None or not any(receiver_name(f) == name for f in enclosing_functions(recv))) and not passes_size(
        awaited
    )


def is_mapping_view(node: Node, parsed: ParsedFile) -> bool:
    fn = node.child_by_field_name("function")
    return (
        fn is not None
        and fn.type == "attribute"
        and parsed.text_of(fn.child_by_field_name("attribute")) in MAPPING_VIEWS
        and is_data(fn.child_by_field_name("object"), parsed)
    )


def is_data_name(node: Node, parsed: ParsedFile) -> bool:
    name = parsed.text_of(node) or ""
    earlier: list[Node] = []
    for function in enclosing_functions(node):
        if name in parameter_names(function):
            return False
        earlier = [value for value in assigned_values(function, name) if value.end_byte < node.start_byte]
        if earlier:
            break
    return bool(earlier) and all(is_data(value, parsed) for value in earlier)


_DATA_RULES: dict[str, Callable[[Node, ParsedFile], bool]] = {
    "await": is_awaited_load,
    "call": is_mapping_view,
    **dict.fromkeys(
        COMPREHENSION_KINDS,
        lambda n, p: any(
            is_data(c.child_by_field_name("right"), p) for c in n.named_children if c.type == "for_in_clause"
        ),
    ),
    "identifier": is_data_name,
}


def unbounded_collection(loop: Node, parsed: ParsedFile) -> Node | None:
    return next((iterable for iterable in loop_iterables(loop) if is_data(iterable, parsed)), None)
