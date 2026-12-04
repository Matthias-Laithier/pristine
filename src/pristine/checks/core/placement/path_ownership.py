import ast
from collections.abc import Iterator
from pathlib import Path

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.contract import ContractError, contract_relative, load_contract, matches_glob
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.calls import calls_of
from pristine.syntax.parsing import ParsedFile, line_of, node_text
from pristine.syntax.python_calls import import_bindings, keyword_values, positional_arguments, qualified_callee
from pristine.syntax.python_strings import is_constant_string

CHECK_ID, PATHS_NAME, MODULE_BINDING, MIN_QUOTED_LENGTH = "STR-14", "paths", "*", 2
REQUIRED_TEXT = {
    "python": ("pathlib", "Path", "os.path", "join", "abspath", "expanduser", "open", "__file__"),
    **dict.fromkeys(SCRIPT_LANGUAGES, ("path",)),
}
MENTIONS_PATH = mentions_any(REQUIRED_TEXT)
MIGRATION_FOLDER_NAMES = frozenset({"alembic", "migrate"})
TRIVIAL_LITERALS = frozenset({"", ".", ".."})
PYTHON_PATH_CALLS = frozenset({"pathlib.Path", "os.path.join", "os.path.abspath", "os.path.expanduser"})
PYTHON_OPEN_CALLEES = frozenset({"open", "builtins.open"})
PATH_MODULES = frozenset({"path", "node:path", "path/posix", "node:path/posix", "path/win32", "node:path/win32"})
SCRIPT_PATH_METHODS = frozenset({"join", "resolve"})
SCRIPT_PATH_NAMESPACES = frozenset({"posix", "win32"})
SCRIPT_PATH_ANCHORS = frozenset({"__dirname", "__filename", "import.meta.dirname", "import.meta.filename"})
MOVE_FIX = "move filesystem path construction into a canonical paths module (paths.py/paths.ts or paths/)"


def _is_statically_exempt(parsed: ParsedFile) -> bool:
    if parsed.is_test:
        return True
    loc = parsed.pure_path
    if loc.stem == PATHS_NAME or loc.name.endswith(".d.ts") or ".config." in loc.name.lower():
        return True
    parents = loc.parent.parts
    return PATHS_NAME in parents or any(
        (low := p.lower()) in MIGRATION_FOLDER_NAMES or "migration" in low for p in parents
    )


def _is_contract_path_file(path: str) -> bool:
    try:
        contract = load_contract(Path(path))
    except ContractError:
        return False
    return any(matches_glob(contract_relative(path, contract.root_dir), pattern) for pattern in contract.path_files)


def _python_string_value(node: Node) -> str | None:
    if not is_constant_string(node) or (text := node_text(node)) is None:
        return None
    try:
        value = ast.literal_eval(text)
    except SyntaxError, ValueError:
        return None
    return value if isinstance(value, str) else None


def _is_python_hardcoded_arg(node: Node) -> bool:
    if node.type == "identifier" and node_text(node) == "__file__":
        return True
    return (value := _python_string_value(node)) is not None and value not in TRIVIAL_LITERALS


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
    return Finding(
        path, line_of(node), CHECK_ID, Severity.ERROR, f"hardcoded filesystem path in '{callee}(...)'; {MOVE_FIX}"
    )


def _python_findings(parsed: ParsedFile) -> list[Finding]:
    bindings = import_bindings(parsed)
    if "open" not in parsed.text and not any(v == "os" or v.startswith(("pathlib", "os.")) for v in bindings.values()):
        return []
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


def _clause_bindings(clause: Node) -> Iterator[tuple[str, str]]:
    for child in clause.named_children:
        if child.type in {"identifier", "namespace_import"}:
            yield node_text(child.named_children[0] if child.named_children else child) or "", MODULE_BINDING
        for spec in child.named_children if child.type == "named_imports" else ():
            name = node_text(spec.child_by_field_name("name")) or ""
            yield node_text(spec.child_by_field_name("alias")) or name, name


def _script_import_bindings(node: Node) -> Iterator[tuple[str, str]]:
    if node.type == "import_statement":
        clause = next((c for c in node.named_children if c.type == "import_clause"), None)
        if clause is not None and _script_string_value(node.child_by_field_name("source")) in PATH_MODULES:
            yield from _clause_bindings(clause)
        return
    value = node.child_by_field_name("value")
    if (
        value is None
        or value.type != "call_expression"
        or node_text(value.child_by_field_name("function")) != "require"
    ):
        return
    args = value.child_by_field_name("arguments")
    if args is None or not args.named_children or _script_string_value(args.named_children[0]) not in PATH_MODULES:
        return
    target = node.child_by_field_name("name") or node
    if target.type == "identifier":
        yield node_text(target) or "", MODULE_BINDING
    for item in target.named_children if target.type == "object_pattern" else ():
        yield (
            node_text(item.child_by_field_name("value") or item) or "",
            node_text(item.child_by_field_name("key") or item) or "",
        )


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
    if (value := _script_string_value(node)) is not None:
        return value not in TRIVIAL_LITERALS
    return "".join((node_text(node) or "").split()) in SCRIPT_PATH_ANCHORS


def _script_findings(parsed: ParsedFile) -> list[Finding]:
    bindings = dict(
        b for node in parsed.nodes_of("import_statement", "variable_declarator") for b in _script_import_bindings(node)
    )
    if not bindings:
        return []
    return [
        _finding(parsed.path, node, callee)
        for node, callee, arguments in calls_of(parsed, "call_expression")
        if _is_script_path_call(callee, bindings) and any(_is_script_hardcoded_arg(arg) for arg in arguments)
    ]


def check_path_ownership(parsed: ParsedFile) -> list[Finding]:
    if _is_statically_exempt(parsed):
        return []
    if parsed.language == "python":
        findings = _python_findings(parsed)
    else:
        findings = _script_findings(parsed) if parsed.language in SCRIPT_LANGUAGES else []
    return [] if findings and _is_contract_path_file(parsed.path) else findings


def _may_construct_paths(parsed: ParsedFile) -> bool:
    return parsed.language in REQUIRED_TEXT and not _is_statically_exempt(parsed) and MENTIONS_PATH(parsed)


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Canonical Filesystem Paths",
    summary=(
        "Hardcoded filesystem path literals or __file__/__dirname anchors passed to pathlib, os.path, open, or "
        "JS/TS path.join/path.resolve outside a canonical paths module (paths.*, paths/, or contract path_files). "
        "Variable-only path calls, tests, migrations, and .d.ts files are exempt."
    ),
    run=requiring(_may_construct_paths, check_path_ownership),
)
