from collections.abc import Iterator
from dataclasses import dataclass

lazy from tree_sitter import Node

from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, all_nodes, is_async, node_text, root_of, typed_nodes
from pristine.syntax.python_calls import keyword_values, positional_arguments, qualified_callee
from pristine.syntax.python_scopes import (
    ASSIGNMENT_KIND,
    CLASS_KIND,
    FUNCTION_KIND,
    ancestors,
    defined_function,
    enclosing_functions,
    module_root,
    parameter_names,
    receiver_name,
)

LIMITER_FACTORIES = frozenset(
    {"asyncio.Semaphore", "asyncio.BoundedSemaphore", "asyncio.Queue", "anyio.Semaphore", "anyio.CapacityLimiter"}
)
ACQUIRING_METHODS = frozenset({"acquire", "get"})
POOLED_CALLS = frozenset({"asyncio.to_thread"})
TASK_WRAPPERS = frozenset({"asyncio.create_task", "asyncio.ensure_future"})
SPAWN_METHODS = frozenset({"create_task", "start_soon"})


@dataclass(frozen=True)
class Limiters:
    named: frozenset[tuple[int, str]]
    attributes: frozenset[str]
    bindings: dict[str, str]


def last_segment(node: Node) -> str:
    return (node_text(node) or "").rsplit(".", 1)[-1]


def limiters_of(source: Node | ParsedFile, bindings: dict[str, str]) -> Limiters:
    root = root_of(source)
    named: set[tuple[int, str]] = set()
    attributes: set[str] = set()
    for assignment in typed_nodes(source, ASSIGNMENT_KIND):
        target, value = assignment.child_by_field_name("left"), assignment.child_by_field_name("right")
        if (
            target is None
            or value is None
            or value.type != "call"
            or qualified_callee(callee_of(value), bindings) not in LIMITER_FACTORIES
        ):
            continue
        holder = next((a for a in ancestors(assignment) if a.type in {FUNCTION_KIND, CLASS_KIND}), None)
        if target.type == "attribute" or (
            target.type == "identifier" and holder is not None and holder.type == CLASS_KIND
        ):
            attributes.add(last_segment(target))
        else:
            scope = next(enclosing_functions(assignment), None)
            named.add((root.id if scope is None else scope.id, node_text(target) or ""))
    return Limiters(frozenset(named), frozenset(attributes), bindings)


def is_limiter(reference: Node, limiters: Limiters) -> bool:
    if reference.type == "attribute":
        return last_segment(reference) in limiters.attributes
    if reference.type != "identifier":
        return False
    text = node_text(reference) or ""
    return any(
        (scope.id, text) in limiters.named for scope in (*enclosing_functions(reference), module_root(reference))
    )


def entered_values(statement: Node) -> list[Node | None]:
    return [
        value.named_children[0] if value.type == "as_pattern" else value
        for item in all_nodes(statement)
        if item.type == "with_item" and (value := item.child_by_field_name("value")) is not None
    ]


def acquired_value(node: Node) -> Node | None:
    awaited = node.named_children[0] if node.type == "await" and node.named_children else None
    function = awaited.child_by_field_name("function") if awaited and awaited.type == "call" else None
    if function is None or function.type != "attribute" or last_segment(function) not in ACQUIRING_METHODS:
        return None
    return function.child_by_field_name("object")


def held_references(body: Node) -> Iterator[Node]:
    for node in all_nodes(body):
        held = entered_values(node) if node.type == "with_statement" and is_async(node) else [acquired_value(node)]
        yield from (reference for reference in held if reference is not None)


def passed_argument(definition: Node, call: Node | None, name: str) -> Node | None:
    arguments_node = None if call is None else call.child_by_field_name("arguments")
    if arguments_node is None:
        return None
    arguments = arguments_node.named_children
    parameters = [parameter for parameter in parameter_names(definition) if parameter != receiver_name(definition)]
    positional = positional_arguments(arguments)
    index = parameters.index(name) if name in parameters else len(positional)
    return positional[index] if index < len(positional) else keyword_values(arguments).get(name)


def acquires_limiter(definition: Node, call: Node | None, limiters: Limiters) -> bool:
    body = definition.child_by_field_name("body")
    for reference in () if body is None else held_references(body):
        name = node_text(reference) or ""
        passed = passed_argument(definition, call, name) if name in parameter_names(definition) else None
        if is_limiter(reference, limiters) or (passed is not None and is_limiter(passed, limiters)):
            return True
    return False


def holds_limiter(body: Node, limiters: Limiters) -> bool:
    return any(is_limiter(reference, limiters) for reference in held_references(body))


def fanned_call(element: Node, limiters: Limiters) -> Node:
    callee = callee_of(element)
    is_wrapper = (
        qualified_callee(callee, limiters.bindings) in TASK_WRAPPERS or callee.rsplit(".", 1)[-1] in SPAWN_METHODS
    )
    arguments = element.child_by_field_name("arguments")
    inner = arguments.named_children[0] if arguments and arguments.named_children else None
    return fanned_call(inner, limiters) if is_wrapper and inner is not None else element


def coroutine_definition(reference: Node, site: Node) -> Node | None:
    if reference.type == "attribute":
        holder = next((scope for scope in ancestors(site) if scope.type == CLASS_KIND), None)
        return None if holder is None else defined_function(holder, last_segment(reference))
    name = node_text(reference) or ""
    return next(
        (defn for scope in (*enclosing_functions(site), module_root(site)) if (defn := defined_function(scope, name))),
        None,
    )


def is_bounded_work(element: Node, limiters: Limiters) -> bool:
    call = fanned_call(element, limiters)
    if call.type != "call":
        definition = coroutine_definition(call, element)
        return definition is not None and acquires_limiter(definition, None, limiters)
    if qualified_callee(callee_of(call), limiters.bindings) in POOLED_CALLS:
        return True
    function = call.child_by_field_name("function")
    definition = None if function is None else coroutine_definition(function, element)
    return definition is not None and acquires_limiter(definition, call, limiters)
