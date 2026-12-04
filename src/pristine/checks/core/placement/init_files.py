from pathlib import Path, PurePath

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import requiring
from pristine.contract import ContractError, load_contract
from pristine.files.path_roles import is_test_path
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import ParsedFile, line_of, node_text
from pristine.syntax.python_strings import STRING_KINDS, is_constant_string

CHECK_ID = "STR-20"
PACKAGE_INIT = "__init__.py"
PYTHON_LANGUAGE = "python"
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
    return parsed.language == PYTHON_LANGUAGE and PurePath(parsed.path).name == PACKAGE_INIT


def _is_exempt(path: str) -> bool:
    location = PurePath(path)
    is_migration = any(
        part.lower() in MIGRATION_FOLDER_NAMES or MIGRATION_FOLDER_MARKER in part.lower()
        for part in location.parent.parts
    )
    return is_test_path(location) or is_migration


def _requires_empty_init(path: str) -> bool:
    try:
        return load_contract(Path(path)).empty_init_files
    except ContractError:
        return False


def _unwrap_expression(node: Node) -> Node:
    if node.type == "expression_statement" and len(node.named_children) == 1:
        return node.named_children[0]
    return node


def _unwrap_parens(node: Node) -> Node:
    current = node
    while current.type == "parenthesized_expression" and len(current.named_children) == 1:
        current = current.named_children[0]
    return current


def _is_module_docstring(node: Node, index: int) -> bool:
    return index == 0 and is_constant_string(_unwrap_parens(_unwrap_expression(node)))


def _expand_literal_children(node: Node) -> list[Node] | None:
    if node.type in CONTAINER_LITERAL_KINDS:
        return [child for child in node.named_children if child.type != "comment"]
    if node.type == "unary_operator":
        op = node_text(node.child_by_field_name("operator"))
        arg = node.child_by_field_name("argument")
        return [arg] if op in UNARY_LITERAL_OPS and arg is not None else None
    if node.type != "dictionary":
        return None
    entries = [child for child in node.named_children if child.type != "comment"]
    if any(entry.type != "pair" for entry in entries):
        return None
    children: list[Node] = []
    for entry in entries:
        key, val = entry.child_by_field_name("key"), entry.child_by_field_name("value")
        if key is None or val is None:
            return None
        children.extend((key, val))
    return children


def _is_constant_literal(node: Node) -> bool:
    stack = [node]
    while stack:
        current = stack.pop()
        if current.type in SCALAR_LITERAL_KINDS or is_constant_string(current):
            continue
        if current.type in STRING_KINDS:
            return False
        children = _expand_literal_children(current)
        if children is None:
            return False
        stack.extend(children)
    return True


def _is_allowed_assignment(node: Node) -> bool:
    statement = _unwrap_expression(node)
    if statement.type != "assignment":
        return False
    left = statement.child_by_field_name("left")
    right = statement.child_by_field_name("right")
    is_allowed_target = left is not None and left.type == "identifier" and node_text(left) in ALLOWED_ASSIGNMENT_NAMES
    return is_allowed_target and right is not None and _is_constant_literal(right)


def _is_allowed_statement(node: Node, index: int) -> bool:
    return node.type in ALLOWED_IMPORT_KINDS or _is_module_docstring(node, index) or _is_allowed_assignment(node)


def check_init_files(parsed: ParsedFile) -> list[Finding]:
    if not _is_python_init(parsed) or _is_exempt(parsed.path):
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
