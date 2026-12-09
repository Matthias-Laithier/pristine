from pathlib import Path

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import requiring
from pristine.contract import ContractError, load_contract
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import ParsedFile, line_of, node_text
from pristine.syntax.python_strings import STRING_KINDS, is_constant_string

CHECK_ID = "STR-20"
PACKAGE_INIT = "__init__.py"
INIT_SUFFIXES = ("/__init__.py", "\\__init__.py")
PYTHON_LANGUAGE, DOCSTRING_KIND, INTERPOLATION_KIND = "python", "docstring", "interpolation"
MIGRATION_FOLDER_MARKER = "migration"
MIGRATION_FOLDER_NAMES = frozenset({"alembic", "migrate"})
ALLOWED_IMPORT_KINDS = frozenset({"import_statement", "import_from_statement", "future_import_statement"})
ALLOWED_ASSIGNMENT_NAMES = frozenset({"__all__", "__version__"})
SCALAR_LITERAL_KINDS = frozenset({"integer", "float", "true", "false", "none"})
CONTAINER_LITERAL_KINDS = frozenset({"list", "tuple", "set", "parenthesized_expression"})
UNARY_LITERAL_OPS = frozenset({"+", "-"})
CODE_MESSAGE = (
    "__init__.py must not contain implementation code; "
    "move definitions to a named module and keep __init__.py empty or re-export only"
)
EMPTY_MESSAGE = "__init__.py must be empty (empty_init_files = true in pristine.toml)"


def _is_python_init(parsed: ParsedFile) -> bool:
    return parsed.language == PYTHON_LANGUAGE and (parsed.path == PACKAGE_INIT or parsed.path.endswith(INIT_SUFFIXES))


def _is_exempt(parsed: ParsedFile) -> bool:
    if parsed.is_test:
        return True
    return any(
        (low := part.lower()) in MIGRATION_FOLDER_NAMES or MIGRATION_FOLDER_MARKER in low
        for part in parsed.pure_path.parent.parts
    )


def _requires_empty_init(path: str) -> bool:
    try:
        return load_contract(Path(path)).empty_init_files
    except ContractError:
        return False


def _unwrap(node: Node, *, include_parens: bool = False) -> Node:
    if node.type == "expression_statement" and node.named_child_count == 1:
        node = node.named_children[0]
    while include_parens and node.type == "parenthesized_expression" and node.named_child_count == 1:
        node = node.named_children[0]
    return node


def _expand_literal_children(node: Node) -> list[Node] | None:
    if node.type in CONTAINER_LITERAL_KINDS:
        return [child for child in node.named_children if child.type != "comment"]
    if node.type == "unary_operator":
        op, arg = node_text(node.child_by_field_name("operator")), node.child_by_field_name("argument")
        return [arg] if op in UNARY_LITERAL_OPS and arg is not None else None
    if node.type != "dictionary":
        return None
    children: list[Node] = []
    for entry in node.named_children:
        if entry.type == "comment":
            continue
        if (
            entry.type != "pair"
            or (key := entry.child_by_field_name("key")) is None
            or (val := entry.child_by_field_name("value")) is None
        ):
            return None
        children.extend((key, val))
    return children


def _is_constant_docstring(node: Node) -> bool:
    return node.type == DOCSTRING_KIND and not any(child.type == INTERPOLATION_KIND for child in node.named_children)


def _is_constant_literal(node: Node) -> bool:
    stack = [node]
    while stack:
        current = stack.pop()
        if current.type in SCALAR_LITERAL_KINDS or is_constant_string(current):
            continue
        if current.type in STRING_KINDS or (children := _expand_literal_children(current)) is None:
            return False
        stack.extend(children)
    return True


def _is_allowed_statement(node: Node, index: int) -> bool:
    if node.type in ALLOWED_IMPORT_KINDS or (
        index == 0 and (_is_constant_docstring(node) or is_constant_string(_unwrap(node, include_parens=True)))
    ):
        return True
    stmt = _unwrap(node)
    if stmt.type != "assignment":
        return False
    left, right = stmt.child_by_field_name("left"), stmt.child_by_field_name("right")
    return (
        left is not None
        and left.type == "identifier"
        and node_text(left) in ALLOWED_ASSIGNMENT_NAMES
        and right is not None
        and _is_constant_literal(right)
    )


def check_init_files(parsed: ParsedFile) -> list[Finding]:
    if not _is_python_init(parsed) or _is_exempt(parsed):
        return []
    statements = [node for node in parsed.root.named_children if node.type != "comment"]
    if not statements:
        return []
    if _requires_empty_init(parsed.path):
        return [Finding(parsed.path, line_of(node), CHECK_ID, Severity.ERROR, EMPTY_MESSAGE) for node in statements]
    return [
        Finding(parsed.path, line_of(node), CHECK_ID, Severity.ERROR, CODE_MESSAGE)
        for index, node in enumerate(statements)
        if not _is_allowed_statement(node, index)
    ]


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="No Code in __init__.py",
    summary=(
        "Python __init__.py files containing implementation code outside empty markers or pure re-export facades "
        "(module docstring, imports, and __all__/__version__ assignments), or any statement when empty_init_files "
        "is enabled in pristine.toml. Tests and migration directories are exempt."
    ),
    run=requiring(_is_python_init, check_init_files),
)
