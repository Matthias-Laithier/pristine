import re
from collections.abc import Callable, Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.injection.python.flow import FlowCache, assigned_values
from pristine.syntax.calls import callee_of
from pristine.syntax.nodes import COMPREHENSION_KINDS
from pristine.syntax.parsing import all_nodes, node_text
from pristine.syntax.python_calls import qualified_callee
from pristine.syntax.python_scopes import (
    ancestors,
    defined_function,
    enclosing_scope,
    module_root,
    parameters,
    returned_values,
)
from pristine.syntax.python_strings import interpolations

BUILTIN_CONVERSIONS = frozenset(["int", "float", "len", "bool"])
SQL_ESCAPING_APIS = frozenset(
    {"psycopg.sql.Identifier", "psycopg.sql.Literal"}
    | {"psycopg2.sql.Identifier", "psycopg2.sql.Literal", "psycopg2.extensions.quote_ident"}
)
SHELL_ESCAPING_APIS = frozenset({"shlex.quote"})
HTML_ESCAPING_APIS = frozenset({"html.escape", "markupsafe.escape", "markupsafe.Markup.escape"})
ESCAPING_BY_CONTEXT = {
    "sql": SQL_ESCAPING_APIS,
    "shell": SHELL_ESCAPING_APIS,
    "eval": frozenset[str](),
    "any": SQL_ESCAPING_APIS | SHELL_ESCAPING_APIS | HTML_ESCAPING_APIS,
}
PREPARER_METHODS = frozenset(["quote", "quote_identifier", "quote_schema"])
CONSTANT_NAME = re.compile(r"_*[A-Z][A-Z0-9_]*")
REQUEST_ATTRIBUTES = frozenset(["GET", "POST", "META", "FILES", "COOKIES", "REQUEST"])
LITERAL_KINDS = frozenset(["integer", "float", "true", "false", "none"])


def is_identifier_preparer(receiver: Node, cache: FlowCache) -> bool:
    if receiver.type == "attribute":
        return node_text(receiver.child_by_field_name("attribute")) == "identifier_preparer"
    if receiver.type != "identifier":
        return False
    values = assigned_values(enclosing_scope(receiver), node_text(receiver) or "", receiver, cache)
    return bool(values) and all(is_identifier_preparer(value, cache) for value in values)


def is_escaping_api(call: Node, cache: FlowCache, context: str = "any") -> bool:
    callee = callee_of(call)
    allowed = ESCAPING_BY_CONTEXT.get(context, ESCAPING_BY_CONTEXT["any"])
    if callee in BUILTIN_CONVERSIONS or qualified_callee(callee, cache.bindings) in allowed:
        return True
    if context not in {"sql", "any"}:
        return False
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
    parts = text.split(".")
    tail = parts[-1]
    if not CONSTANT_NAME.fullmatch(tail) or tail in REQUEST_ATTRIBUTES:
        return False
    return len(parts) == 1 or (bool(parts[0]) and parts[0][0].isupper())


def is_trusted(node: Node | None, cache: FlowCache, context: str = "any") -> bool:
    rule = None if node is None else _TRUST_RULES.get(node.type)
    return node is not None and (node.type in LITERAL_KINDS or (rule is not None and rule(node, cache, context)))


def enclosing_loops(node: Node) -> Iterator[Node]:
    for ancestor in ancestors(node):
        clauses = ancestor.named_children if ancestor.type in COMPREHENSION_KINDS else (ancestor,)
        yield from (clause for clause in clauses if clause.type in {"for_statement", "for_in_clause"})


def is_constant_name(node: Node, cache: FlowCache, context: str = "any") -> bool:
    name = node_text(node) or ""
    sources = (
        src
        for loop in enclosing_loops(node)
        if node_text(loop.child_by_field_name("left")) == name
        and (src := loop.child_by_field_name("right")) is not None
        and not (src.start_byte <= node.start_byte and node.end_byte <= src.end_byte)
    )
    if any(is_trusted(src, cache, context) for src in sources):
        return True
    scope = enclosing_scope(node)
    if name in parameters(scope):
        return False
    if values := assigned_values(scope, name, node, cache):
        return all(is_trusted(value, cache, context) for value in values)
    return is_constant_reference(name)


def is_repeated_literal(node: Node, cache: FlowCache, context: str = "any") -> bool:
    if node_text(node.child_by_field_name("operator")) != "*":
        return False
    return any(
        op is not None and op.type == "list" and is_trusted(op, cache, context)
        for op in (node.child_by_field_name("left"), node.child_by_field_name("right"))
    )


def is_escaping_helper(call: Node, cache: FlowCache, context: str = "any") -> bool:
    helper = local_helper(call)
    if helper is None or helper.start_byte <= call.start_byte < helper.end_byte:
        return False
    returned = returned_values(helper)
    return bool(returned) and all(
        v is not None
        and not any(c.type == "call" and local_helper(c) is not None for c in all_nodes(v))
        and is_trusted(v, cache, context)
        for v in returned
    )


def is_escaping_or_literal_join(node: Node, cache: FlowCache, context: str = "any") -> bool:
    fn, arguments = node.child_by_field_name("function"), node.child_by_field_name("arguments")
    if fn is None or arguments is None:
        return False
    values = arguments.named_children if arguments.type == "argument_list" else [arguments]
    is_literal_join = (
        fn.type == "attribute"
        and node_text(fn.child_by_field_name("attribute")) == "join"
        and is_trusted(fn.child_by_field_name("object"), cache, context)
        and all(is_trusted(value, cache, context) for value in values)
    )
    return is_literal_join or is_escaping_api(node, cache, context) or is_escaping_helper(node, cache, context)


_TRUST_RULES: dict[str, Callable[[Node, FlowCache, str], bool]] = {
    **dict.fromkeys(
        ("string", "concatenated_string"), lambda n, c, k: all(is_trusted(i, c, k) for i in interpolations(n))
    ),
    **dict.fromkeys(
        ("list", "tuple", "set", "parenthesized_expression"),
        lambda n, c, k: all(is_trusted(ch, c, k) for ch in n.named_children),
    ),
    **dict.fromkeys(COMPREHENSION_KINDS, lambda n, c, k: is_trusted(n.child_by_field_name("body"), c, k)),
    "subscript": lambda n, c, k: is_trusted(n.child_by_field_name("value"), c, k),
    "attribute": lambda n, _, __: is_constant_reference(node_text(n) or ""),
    "identifier": is_constant_name,
    "binary_operator": is_repeated_literal,
    "call": is_escaping_or_literal_join,
}
