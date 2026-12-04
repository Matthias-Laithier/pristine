import ast
from collections.abc import Iterator
from pathlib import Path, PurePath

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.contract import ContractError, contract_relative, load_contract, matches_glob
from pristine.files.path_roles import is_test_path
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.calls import calls_of
from pristine.syntax.parsing import ParsedFile, line_of, node_text
from pristine.syntax.python_calls import import_bindings, keyword_values, positional_arguments, qualified_callee
from pristine.syntax.python_strings import is_constant_string

CHECK_ID = "STR-14"
REQUIRED_TEXT = {
    "python": ("pathlib", "Path", "os.path", "join", "abspath", "expanduser", "open", "__file__"),
    **dict.fromkeys(SCRIPT_LANGUAGES, ("join", "resolve", "path", "__dirname", "__filename", "import.meta")),
}
PATHS_NAME = "paths"
TYPE_DECLARATION_SUFFIX = ".d.ts"
MIGRATION_FOLDER_MARKER = "migration"
MIGRATION_FOLDER_NAMES = frozenset({"alembic", "migrate"})
TRIVIAL_LITERALS = frozenset({"", ".", ".."})
PYTHON_PATH_ANCHOR = "__file__"
PYTHON_PATH_CALLS = frozenset({"pathlib.Path", "os.path.join", "os.path.abspath", "os.path.expanduser"})
PYTHON_OPEN_CALLEES = frozenset({"open", "builtins.open"})
PATH_MODULES = frozenset({"path", "node:path", "path/posix", "node:path/posix", "path/win32", "node:path/win32"})
SCRIPT_PATH_METHODS = frozenset({"join", "resolve"})
SCRIPT_PATH_NAMESPACES = frozenset({"posix", "win32"})
SCRIPT_PATH_ANCHORS = frozenset({"__dirname", "__filename", "import.meta.dirname", "import.meta.filename"})
IMPORT_OR_DECLARATOR_KINDS = frozenset({"import_statement", "variable_declarator"})
MODULE_BINDING = "*"
REQUIRE_NAME = "require"
MIN_QUOTED_LENGTH = 2
MOVE_FIX = "move filesystem path construction into a canonical paths module (paths.py/paths.ts or paths/)"


def _is_statically_exempt(path: str) -> bool:
    location = PurePath(path)
    parents = location.parent.parts
    is_migration = any(p.lower() in MIGRATION_FOLDER_NAMES or MIGRATION_FOLDER_MARKER in p.lower() for p in parents)
    return (
        location.stem == PATHS_NAME
        or PATHS_NAME in parents
        or location.name.endswith(TYPE_DECLARATION_SUFFIX)
        or ".config." in location.name.lower()
        or is_test_path(location)
        or is_migration
    )


def _is_contract_path_file(path: str) -> bool:
    try:
        contract = load_contract(Path(path))
    except ContractError:
        return False
    return any(matches_glob(contract_relative(path, contract.root_dir), pattern) for pattern in contract.path_files)


def _python_string_value(node: Node) -> str | None:
    text = node_text(node) if is_constant_string(node) else None
    if text is None:
        return None
    try:
        value = ast.literal_eval(text)
    except SyntaxError, ValueError:
        return None
    return value if isinstance(value, str) else None


def _is_python_hardcoded_arg(node: Node) -> bool:
    value = _python_string_value(node)
    return (node.type == "identifier" and node_text(node) == PYTHON_PATH_ANCHOR) or (
        value is not None and value not in TRIVIAL_LITERALS
    )


def _is_hardcoded_python_call(callee: str, arguments: list[Node], bindings: dict[str, str]) -> bool:
    qualified = qualified_callee(callee, bindings)
    if qualified in PYTHON_PATH_CALLS:
        return any(_is_python_hardcoded_arg(arg) for arg in positional_arguments(arguments))
    if callee not in PYTHON_OPEN_CALLEES and qualified not in PYTHON_OPEN_CALLEES:
        return False
    positional = positional_arguments(arguments)
    target = positional[0] if positional else keyword_values(arguments).get("file")
    return target is not None and (value := _python_string_value(target)) is not None and value not in TRIVIAL_LITERALS


def _finding(path: str, node: Node, callee: str) -> Finding:
    message = f"hardcoded filesystem path in '{callee}(...)'; {MOVE_FIX}"
    return Finding(path, line_of(node), CHECK_ID, Severity.ERROR, message)


def _python_findings(parsed: ParsedFile) -> list[Finding]:
    bindings = import_bindings(parsed)
    return [
        _finding(parsed.path, node, callee)
        for node, callee, arguments in calls_of(parsed, "call")
        if _is_hardcoded_python_call(callee, arguments, bindings)
    ]


def _script_string_value(node: Node | None) -> str | None:
    if node is None or node.type not in {"string", "template_string"}:
        return None
    if node.type == "template_string" and any(child.type == "template_substitution" for child in node.named_children):
        return None
    text = node_text(node) or ""
    return text[1:-1] if len(text) >= MIN_QUOTED_LENGTH else None


def _script_clause_bindings(clause: Node) -> Iterator[tuple[str, str]]:
    for child in clause.named_children:
        if child.type in {"identifier", "namespace_import"}:
            yield node_text(child.named_children[0] if child.named_children else child) or "", MODULE_BINDING
        for spec in child.named_children if child.type == "named_imports" else []:
            name = node_text(spec.child_by_field_name("name")) or ""
            yield node_text(spec.child_by_field_name("alias")) or name, name


def _script_import_bindings(node: Node) -> Iterator[tuple[str, str]]:
    value = node.child_by_field_name("value")
    args = (
        value.child_by_field_name("arguments")
        if value is not None
        and value.type == "call_expression"
        and node_text(value.child_by_field_name("function")) == REQUIRE_NAME
        else None
    )
    if args is not None and args.named_children and _script_string_value(args.named_children[0]) in PATH_MODULES:
        target = node.child_by_field_name("name") or node
        if target.type == "identifier":
            yield node_text(target) or "", MODULE_BINDING
        for item in target.named_children if target.type == "object_pattern" else []:
            yield (
                node_text(item.child_by_field_name("value") or item) or "",
                node_text(item.child_by_field_name("key") or item) or "",
            )
    clause = next((child for child in node.named_children if child.type == "import_clause"), None)
    if clause is not None and _script_string_value(node.child_by_field_name("source")) in PATH_MODULES:
        yield from _script_clause_bindings(clause)


def _is_script_path_call(callee: str, bindings: dict[str, str]) -> bool:
    match callee.split("."):
        case [name]:
            return bindings.get(name) in SCRIPT_PATH_METHODS
        case [root, method]:
            bound = bindings.get(root)
            return (bound == MODULE_BINDING or bound in SCRIPT_PATH_NAMESPACES) and method in SCRIPT_PATH_METHODS
        case [root, ns, method]:
            return (
                bindings.get(root) == MODULE_BINDING and ns in SCRIPT_PATH_NAMESPACES and method in SCRIPT_PATH_METHODS
            )
        case _:
            return False


def _is_script_hardcoded_arg(node: Node) -> bool:
    value = _script_string_value(node)
    if value is not None:
        return value not in TRIVIAL_LITERALS
    return "".join((node_text(node) or "").split()) in SCRIPT_PATH_ANCHORS


def _script_findings(parsed: ParsedFile) -> list[Finding]:
    bindings = dict(b for node in parsed.nodes_of(*IMPORT_OR_DECLARATOR_KINDS) for b in _script_import_bindings(node))
    return [
        _finding(parsed.path, node, callee)
        for node, callee, arguments in calls_of(parsed, "call_expression")
        if _is_script_path_call(callee, bindings) and any(_is_script_hardcoded_arg(arg) for arg in arguments)
    ]


def check_path_ownership(parsed: ParsedFile) -> list[Finding]:
    if _is_statically_exempt(parsed.path):
        return []
    if parsed.language == "python":
        findings = _python_findings(parsed)
    else:
        findings = _script_findings(parsed) if parsed.language in SCRIPT_LANGUAGES else []
    return [] if findings and _is_contract_path_file(parsed.path) else findings


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Canonical Filesystem Paths",
    summary=(
        "Hardcoded filesystem path literals or __file__/__dirname anchors passed to pathlib, os.path, open, or "
        "JS/TS path.join/path.resolve outside a canonical paths module (paths.*, paths/, or contract path_files). "
        "Variable-only path calls, tests, migrations, and .d.ts files are exempt."
    ),
    run=requiring(mentions_any(REQUIRED_TEXT), check_path_ownership),
)
