import re
from collections.abc import Callable, Iterator
from dataclasses import dataclass, field

lazy from tree_sitter import Node

from pristine.syntax.calls import callee_of
from pristine.syntax.nodes import COMPREHENSION_KINDS, SyntaxNode
from pristine.syntax.parsing import ParsedFile, all_nodes, node_text
from pristine.syntax.python_calls import import_bindings, qualified_callee
from pristine.syntax.python_scopes import (
    ancestors,
    defined_function,
    enclosing_scope,
    module_root,
    own_nodes,
    parameters,
    returned_values,
)
from pristine.syntax.python_strings import interpolations

ASSIGNMENT_KINDS = frozenset({"assignment", "augmented_assignment"})
MUTATING_METHODS = frozenset(["append", "extend", "insert", "add", "update", "setdefault"])
BUILTIN_CONVERSIONS = frozenset(["int", "float", "len", "bool"])
ESCAPING_APIS = frozenset(
    {"shlex.quote", "html.escape", "markupsafe.escape", "markupsafe.Markup.escape", "psycopg.sql.Identifier"}
    | {"psycopg.sql.Literal", "psycopg2.sql.Identifier", "psycopg2.sql.Literal", "psycopg2.extensions.quote_ident"}
)
PREPARER_METHODS = frozenset(["quote", "quote_identifier", "quote_schema"])
CONSTANT_NAME = re.compile(r"_*[A-Z][A-Z0-9_]*")
REQUEST_ATTRIBUTES = frozenset(["GET", "POST", "META", "FILES", "COOKIES", "REQUEST"])
LITERAL_KINDS = frozenset(["integer", "float", "true", "false", "none"])


@dataclass(frozen=True)
class FlowCache:
    bindings: dict[str, str]
    stores: dict[int, dict[str, list[SyntaxNode]]] = field(default_factory=dict)


def _new_flow_cache(parsed: ParsedFile) -> FlowCache:
    return FlowCache(import_bindings(parsed))


def flow_cache(parsed: ParsedFile) -> FlowCache:
    return parsed.shared(FlowCache, _new_flow_cache)


def _store_target(node: Node) -> str | None:
    if node.type in ASSIGNMENT_KINDS:
        target = node.child_by_field_name("left")
        holder = target.child_by_field_name("value") if target and target.type == "subscript" else target
        return node_text(holder) if holder and holder.type == "identifier" else None
    if node.type != "call":
        return None
    fn = node.child_by_field_name("function")
    if fn is None or fn.type != "attribute" or node_text(fn.child_by_field_name("attribute")) not in MUTATING_METHODS:
        return None
    receiver = fn.child_by_field_name("object")
    return node_text(receiver) if receiver and receiver.type == "identifier" else None


def _scope_stores(scope: Node, cache: FlowCache) -> dict[str, list[Node]]:
    if (cached := cache.stores.get(scope.id)) is not None:
        return cached
    stores: dict[str, list[Node]] = {}
    for node in own_nodes(scope):
        if (target := _store_target(node)) is not None:
            stores.setdefault(target, []).append(node)
    cache.stores[scope.id] = stores
    return stores


def assigned_values(scope: Node, name: str, before: Node, cache: FlowCache) -> list[Node]:
    earlier = [node for node in _scope_stores(scope, cache).get(name, ()) if node.end_byte < before.start_byte]
    stored = [v for n in earlier if n.type in ASSIGNMENT_KINDS and (v := n.child_by_field_name("right")) is not None]
    if not stored:
        return []
    arg_nodes = (n.child_by_field_name("arguments") for n in earlier if n.type == "call")
    return stored + [arg for args in arg_nodes if args is not None for arg in args.named_children]


def is_identifier_preparer(receiver: Node, cache: FlowCache) -> bool:
    if receiver.type == "attribute":
        return node_text(receiver.child_by_field_name("attribute")) == "identifier_preparer"
    if receiver.type != "identifier":
        return False
    values = assigned_values(enclosing_scope(receiver), node_text(receiver) or "", receiver, cache)
    return bool(values) and all(is_identifier_preparer(value, cache) for value in values)


def is_escaping_api(call: Node, cache: FlowCache) -> bool:
    callee = callee_of(call)
    if callee in BUILTIN_CONVERSIONS or qualified_callee(callee, cache.bindings) in ESCAPING_APIS:
        return True
    fn = call.child_by_field_name("function")
    receiver = None if fn is None else fn.child_by_field_name("object")
    return (
        fn is not None
        and node_text(fn.child_by_field_name("attribute")) in PREPARER_METHODS
        and receiver is not None
        and is_identifier_preparer(receiver, cache)
    )


def local_helper(call: Node) -> Node | None:
    fn = call.child_by_field_name("function")
    return defined_function(module_root(call), node_text(fn)) if fn and fn.type == "identifier" else None


def is_constant_reference(text: str) -> bool:
    return any(CONSTANT_NAME.fullmatch(s) for s in text.split(".") if s not in REQUEST_ATTRIBUTES)


def is_trusted(node: Node | None, cache: FlowCache) -> bool:
    rule = None if node is None else _TRUST_RULES.get(node.type)
    return node is not None and (node.type in LITERAL_KINDS or (rule is not None and rule(node, cache)))


def enclosing_loops(node: Node) -> Iterator[Node]:
    for ancestor in ancestors(node):
        clauses = ancestor.named_children if ancestor.type in COMPREHENSION_KINDS else (ancestor,)
        yield from (clause for clause in clauses if clause.type in {"for_statement", "for_in_clause"})


def is_constant_name(node: Node, cache: FlowCache) -> bool:
    name = node_text(node) or ""
    if is_constant_reference(name):
        return True
    sources = (
        src
        for loop in enclosing_loops(node)
        if node_text(loop.child_by_field_name("left")) == name
        and (src := loop.child_by_field_name("right")) is not None
        and not (src.start_byte <= node.start_byte and node.end_byte <= src.end_byte)
    )
    if any(is_trusted(src, cache) for src in sources):
        return True
    scope = enclosing_scope(node)
    values = [] if name in parameters(scope) else assigned_values(scope, name, node, cache)
    return bool(values) and all(is_trusted(value, cache) for value in values)


def is_repeated_literal(node: Node, cache: FlowCache) -> bool:
    if node_text(node.child_by_field_name("operator")) != "*":
        return False
    return any(
        op is not None and op.type == "list" and is_trusted(op, cache)
        for op in (node.child_by_field_name("left"), node.child_by_field_name("right"))
    )


def is_escaping_helper(call: Node, cache: FlowCache) -> bool:
    helper = local_helper(call)
    if helper is None or helper.start_byte <= call.start_byte < helper.end_byte:
        return False
    returned = returned_values(helper)
    return bool(returned) and all(
        v is not None
        and not any(c.type == "call" and local_helper(c) is not None for c in all_nodes(v))
        and is_trusted(v, cache)
        for v in returned
    )


def is_escaping_or_literal_join(node: Node, cache: FlowCache) -> bool:
    fn, arguments = node.child_by_field_name("function"), node.child_by_field_name("arguments")
    if fn is None or arguments is None:
        return False
    values = arguments.named_children if arguments.type == "argument_list" else [arguments]
    is_literal_join = (
        fn.type == "attribute"
        and node_text(fn.child_by_field_name("attribute")) == "join"
        and is_trusted(fn.child_by_field_name("object"), cache)
        and all(is_trusted(value, cache) for value in values)
    )
    return is_literal_join or is_escaping_api(node, cache) or is_escaping_helper(node, cache)


_TRUST_RULES: dict[str, Callable[[Node, FlowCache], bool]] = {
    **dict.fromkeys(("string", "concatenated_string"), lambda n, c: all(is_trusted(i, c) for i in interpolations(n))),
    **dict.fromkeys(
        ("list", "tuple", "set", "parenthesized_expression"),
        lambda n, c: all(is_trusted(ch, c) for ch in n.named_children),
    ),
    **dict.fromkeys(COMPREHENSION_KINDS, lambda n, c: is_trusted(n.child_by_field_name("body"), c)),
    "subscript": lambda n, c: is_trusted(n.child_by_field_name("value"), c),
    "attribute": lambda n, _: is_constant_reference(node_text(n) or ""),
    "identifier": is_constant_name,
    "binary_operator": is_repeated_literal,
    "call": is_escaping_or_literal_join,
}
