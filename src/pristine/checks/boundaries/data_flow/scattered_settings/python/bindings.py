from collections.abc import Callable

lazy from tree_sitter import Node

from pristine.syntax.parsing import ParsedFile, function_name
from pristine.syntax.python_scopes import ancestors, own_nodes

PYTHON_FUNCTION_KINDS = frozenset({"function_definition", "lambda"})
PYTHON_SCOPE_KINDS = PYTHON_FUNCTION_KINDS | {"module"}
COMPREHENSION_KINDS = frozenset(
    {"list_comprehension", "set_comprehension", "dictionary_comprehension", "generator_expression"}
)
PATTERN_CONTAINERS = frozenset(
    {
        "pattern_list",
        "tuple_pattern",
        "list_pattern",
        "list_splat_pattern",
        "splat_pattern",
        "case_pattern",
        "union_pattern",
    }
)
PATTERN_PARENT_KINDS = frozenset({"case_pattern", "keyword_pattern", "union_pattern", "as_pattern_target"})
OUTER_DECL_KINDS = frozenset({"global_statement", "nonlocal_statement"})
BODY_EVENT_KINDS = frozenset(
    {
        "assignment",
        "augmented_assignment",
        "named_expression",
        "call",
        "for_statement",
        "with_statement",
        "function_definition",
        "class_definition",
        "import_statement",
        "import_from_statement",
    }
)
KEYWORD_PATTERN_ARITY = 2


def _pattern_children(node: Node) -> list[Node]:
    if node.type == "as_pattern":
        alias = node.child_by_field_name("alias")
        return [alias] if alias is not None else []
    if node.type in {"as_pattern_target", "list_splat_pattern", "splat_pattern"}:
        return [node.named_child(0)] if node.named_child_count else []
    if node.type == "dict_pattern":
        return [child for child in node.named_children if child.type != "string"]
    if node.type == "keyword_pattern":
        return [node.named_child(1)] if node.named_child_count >= KEYWORD_PATTERN_ARITY else []
    if node.type == "class_pattern":
        return [child for child in node.named_children if child.type in {"case_pattern", "splat_pattern"}]
    return list(node.named_children) if node.type in PATTERN_CONTAINERS else []


def binding_identifiers(parsed: ParsedFile, node: Node | None) -> set[str]:
    if node is None:
        return set()
    if node.type == "identifier":
        name = parsed.text_of(node)
        return {name} if name is not None and name and name != "_" else set()
    if node.type == "dotted_name" and node.named_child_count == 1:
        parent = node.parent
        if parent is not None and parent.type in PATTERN_PARENT_KINDS:
            return binding_identifiers(parsed, node.named_child(0))
    return {name for child in _pattern_children(node) for name in binding_identifiers(parsed, child)}


def with_bound_names(parsed: ParsedFile, anc: Node) -> set[str]:
    clause = next((c for c in anc.named_children if c.type == "with_clause"), None)
    items = clause.named_children if clause is not None else ()
    return {
        name
        for item in items
        if (val := item.child_by_field_name("value")) is not None and val.type == "as_pattern"
        for name in binding_identifiers(parsed, val.child_by_field_name("alias"))
    }


def _block_names(parsed: ParsedFile, anc: Node) -> set[str]:
    if anc.type in {"except_clause", "except_group_clause", "case_clause"}:
        target_kind = "case_pattern" if anc.type == "case_clause" else "as_pattern"
        return {
            name
            for child in anc.named_children
            if child.type == target_kind
            for name in binding_identifiers(parsed, child)
        }
    if anc.type in COMPREHENSION_KINDS:
        return {
            name
            for child in anc.named_children
            if child.type == "for_in_clause"
            for name in binding_identifiers(parsed, child.child_by_field_name("left"))
        }
    return set()


def is_locally_shadowed(parsed: ParsedFile, node: Node, name: str, declared_by_scope: dict[int, set[str]]) -> bool:
    if name in block_shadowed_names(parsed, node, stop_at_function=False):
        return True
    return any(
        scope.type in PYTHON_FUNCTION_KINDS and name in declared_by_scope.get(scope.id, set())
        for scope in ancestors(node)
    )


def py_try_handler_partition(
    try_stmt: Node, anc: Node, handlers: list[Node], handler_block: Callable[[Node], Node | None]
) -> tuple[list[Node | None], list[Node | None], tuple[tuple[int, int], ...]] | None:
    if anc not in handlers:
        return None
    idx = handlers.index(anc)
    prior = [try_stmt.child_by_field_name("body"), *(handler_block(h) for h in handlers[:idx])]
    rest = [handler_block(h) for h in handlers[idx + 1 :]]
    trailing = tuple((h.start_byte, h.end_byte) for h in handlers[idx + 1 :])
    return prior, rest, trailing


def py_if_branch_partition(
    anc: Node, branch: Node
) -> tuple[Node, list[Node | None], list[Node | None], int | None] | None:
    if_stmt = anc if anc.type == "if_statement" else anc.parent
    if if_stmt is None or if_stmt.type != "if_statement":
        return None
    else_clause = next((c for c in if_stmt.named_children if c.type == "else_clause"), None)
    if else_clause is None:
        return None
    cons = if_stmt.child_by_field_name("consequence")
    elifs = [c for c in if_stmt.named_children if c.type == "elif_clause"]
    elif_bodies = [c.child_by_field_name("consequence") for c in elifs]
    else_body = else_clause.child_by_field_name("body")
    if anc.type == "else_clause":
        return if_stmt, [cons, *elif_bodies], [], None
    if anc.type == "if_statement":
        return if_stmt, [], [*elif_bodies, else_body], branch.end_byte
    idx = elifs.index(anc)
    return if_stmt, [cons, *elif_bodies[:idx]], [*elif_bodies[idx + 1 :], else_body], anc.end_byte


def outer_declared_names(parsed: ParsedFile, body: Node) -> frozenset[str]:
    stop = PYTHON_FUNCTION_KINDS | {"class_definition"}
    return frozenset(
        name
        for stmt in own_nodes(body, stop, kinds=OUTER_DECL_KINDS)
        for child in stmt.named_children
        if child.type == "identifier" and (name := parsed.text_of(child)) is not None
    )


def py_event_order(node: Node) -> tuple[int, int]:
    if node.type in {"assignment", "augmented_assignment", "named_expression", "call"}:
        return node.end_byte, -node.start_byte
    if node.type in {"for_statement", "with_statement"}:
        body = node.child_by_field_name("body")
        return (body.start_byte if body is not None else node.start_byte), -node.end_byte
    return node.start_byte, -node.end_byte


def enclosing_py_function(node: Node) -> Node | None:
    return next((scope for scope in ancestors(node) if scope.type in PYTHON_FUNCTION_KINDS), None)


def is_in_pytest_hook(node: Node) -> bool:
    return any(
        scope.type == "function_definition" and function_name(scope).startswith("pytest_") for scope in ancestors(node)
    )


def block_shadowed_names(parsed: ParsedFile, node: Node, *, stop_at_function: bool = True) -> set[str]:
    names: set[str] = set()
    for anc in ancestors(node):
        if stop_at_function and anc.type in PYTHON_FUNCTION_KINDS:
            break
        names.update(_block_names(parsed, anc))
    return names
