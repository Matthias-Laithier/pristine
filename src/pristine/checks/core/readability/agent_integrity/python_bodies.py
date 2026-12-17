lazy from tree_sitter import Node

from pristine.syntax.parsing import is_docstring, line_of


def sole_statement(body: Node) -> Node | None:
    statements = [child for child in body.named_children if child.type != "comment" and not is_docstring(child)]
    return statements[0] if len(statements) == 1 else None


def is_ellipsis(statement: Node) -> bool:
    node = statement
    while node.type in {"expression_statement", "parenthesized_expression"} and node.named_child_count == 1:
        node = node.named_child(0)
    return node.type == "ellipsis"


def function_ellipsis(body: Node) -> Node | None:
    parent = body.parent
    if parent is None or parent.type != "function_definition":
        return None
    only = sole_statement(body)
    return only if only is not None and is_ellipsis(only) else None


def body_error(block: Node, *, has_ellipsis: bool, stub_file: bool) -> tuple[int, str] | None:
    if has_ellipsis and (ellipsis := function_ellipsis(block)) is not None:
        if stub_file:
            return None
        return line_of(ellipsis), "use an indented 'pass' instead of '...' as the sole function body"
    colon = block.prev_sibling
    first = block.named_child(0) if block.named_child_count else None
    if colon is not None and colon.type == ":" and first is not None and line_of(colon) == line_of(first):
        return line_of(first), "start the body on a new line after ':'"
    return None
