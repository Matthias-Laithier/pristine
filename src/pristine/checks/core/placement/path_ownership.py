import ast
import re
from collections.abc import Iterator
from pathlib import Path

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.contract.loading import contract_relative, load_contract, matches_glob
from pristine.contract.schema import ContractError
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.calls import compact_str
from pristine.syntax.parsing import ParsedFile, line_of
from pristine.syntax.python_calls import import_bindings, keyword_values, positional_arguments
from pristine.syntax.python_strings import is_constant_string

CHECK_ID, PATHS_NAME, MODULE_BINDING, MIN_QUOTED_LENGTH = "STR-14", "paths", "*", 2
EXEMPT_PATH = re.compile(r"paths|alembic|migrat|\.d\.ts|\.config\.", re.IGNORECASE)
MIGRATION_FOLDERS, TRIVIAL_LITERALS = frozenset({"alembic", "migrate"}), frozenset({"", ".", ".."})
PYTHON_PATH_CALLS = frozenset({"pathlib.Path", "os.path.join", "os.path.abspath", "os.path.expanduser"})
PY_IMPORT_MODS = frozenset({"pathlib", "os", "os.path", "builtins"})
PY_SUFFIXES = {
    "pathlib": (".Path",),
    "os": (".path.join", ".path.abspath", ".path.expanduser"),
    "os.path": (".join", ".abspath", ".expanduser"),
    "builtins": (".open",),
    MODULE_BINDING: (".join", ".resolve", ".posix.join", ".posix.resolve", ".win32.join", ".win32.resolve"),
    "posix": (".join", ".resolve"),
    "win32": (".join", ".resolve"),
}
SCRIPT_PATH_METHODS = frozenset({"join", "resolve"})
PATH_MODULES = frozenset({"path", "node:path", "path/posix", "node:path/posix", "path/win32", "node:path/win32"})
SCRIPT_PATH_ANCHORS = frozenset({"__dirname", "__filename", "import.meta.dirname", "import.meta.filename"})
MOVE_FIX = "move filesystem path construction into a canonical paths module (paths.py/paths.ts or paths/)"
FINDING_MSG = f"hardcoded filesystem path in '{{}}(...)'; {MOVE_FIX}"


def _is_statically_exempt(parsed: ParsedFile) -> bool:
    if EXEMPT_PATH.search(parsed.path) is None:
        return False
    loc = parsed.pure_path
    if loc.stem == PATHS_NAME or loc.name.endswith(".d.ts") or ".config." in loc.name.lower():
        return True
    parts = loc.parent.parts
    return PATHS_NAME in parts or any((lo := p.lower()) in MIGRATION_FOLDERS or "migration" in lo for p in parts)


def _is_contract_path_file(path: str) -> bool:
    try:
        contract = load_contract(Path(path))
    except ContractError:
        return False
    return any(matches_glob(contract_relative(path, contract.root_dir), p) for p in contract.path_files)


def _py_str(node: Node, parsed: ParsedFile) -> str | None:
    if not is_constant_string(node) or (text := parsed.text_of(node)) is None:
        return None
    try:
        return value if isinstance(value := ast.literal_eval(text), str) else None
    except SyntaxError, ValueError:
        return None


def _expand(bindings: dict[str, str], direct: frozenset[str], keys: frozenset[str]) -> set[str]:
    targets = {local for local, target in bindings.items() if target in direct}
    targets.update(f"{local}{ext}" for local, t in bindings.items() if t in keys for ext in PY_SUFFIXES[t])
    return targets


def _matching_calls(parsed: ParsedFile, calls: list[Node], targets: set[str]) -> Iterator[tuple[Node, str, list[Node]]]:
    for node in calls:
        fn = node.child_by_field_name("function")
        if fn is None or (kind := fn.type) not in {"identifier", "attribute", "member_expression"}:
            continue
        text = parsed.text_of(fn) or ""
        callee = text if kind == "identifier" else compact_str(text)
        if callee in targets and (args := node.child_by_field_name("arguments")) is not None:
            yield node, callee, args.named_children


def _hardcoded_py_args(arguments: list[Node], parsed: ParsedFile, *, is_path: bool) -> bool:
    pos = positional_arguments(arguments)
    if is_path:
        return any(
            (a.type == "identifier" and parsed.text_of(a) == "__file__")
            or ((v := _py_str(a, parsed)) is not None and v not in TRIVIAL_LITERALS)
            for a in pos
        )
    target = pos[0] if pos else keyword_values(arguments).get("file")
    return target is not None and (v := _py_str(target, parsed)) is not None and v not in TRIVIAL_LITERALS


def _has_py_path_import(parsed: ParsedFile) -> bool:
    bt = parsed.nodes_by_type
    for s in bt.get("import_from_statement", ()):
        if (parsed.text_of(s.child_by_field_name("module_name")) or "") in PY_IMPORT_MODS:
            return True
    return any(
        (parsed.text_of(n) or "").partition(".")[0].partition(" ")[0] in PY_IMPORT_MODS
        for s in bt.get("import_statement", ())
        for n in s.children_by_field_name("name")
    )


def _python_findings(parsed: ParsedFile) -> list[Finding]:
    if (calls := parsed.nodes_by_type.get("call")) is None:
        return []
    text = parsed.text
    path_targets, open_targets = set[str](), set[str]()
    if _has_py_path_import(parsed):
        bindings = import_bindings(parsed)
        path_targets = _expand(bindings, PYTHON_PATH_CALLS, frozenset({"pathlib", "os", "os.path"}))
        open_targets = _expand(bindings, frozenset({"builtins.open"}), frozenset({"builtins"}))
    if "open" in text and ("open(" in text or re.search(r"\bopen\b", text) is not None):
        open_targets.update(("open", "builtins.open"))
    if not (all_targets := path_targets | open_targets):
        return []
    return [
        Finding(parsed.path, line_of(n), CHECK_ID, Severity.ERROR, FINDING_MSG.format(c))
        for n, c, args in _matching_calls(parsed, calls, all_targets)
        if _hardcoded_py_args(args, parsed, is_path=c in path_targets)
    ]


def _script_str(node: Node | None, parsed: ParsedFile) -> str | None:
    if node is None or node.type not in {"string", "template_string"}:
        return None
    if node.type == "template_string" and any(c.type == "template_substitution" for c in node.named_children):
        return None
    return text[1:-1] if len(text := parsed.text_of(node) or "") >= MIN_QUOTED_LENGTH else None


def _clause_bindings(clause: Node, parsed: ParsedFile) -> Iterator[tuple[str, str]]:
    for ch in clause.named_children:
        if ch.type in {"identifier", "namespace_import"}:
            yield parsed.text_of(ch.named_children[0] if ch.named_children else ch) or "", MODULE_BINDING
        for s in ch.named_children if ch.type == "named_imports" else ():
            name = parsed.text_of(s.child_by_field_name("name")) or ""
            yield parsed.text_of(s.child_by_field_name("alias")) or name, name


def _script_bindings(node: Node, parsed: ParsedFile) -> Iterator[tuple[str, str]]:
    if node.type == "import_statement":
        clause = next((c for c in node.named_children if c.type == "import_clause"), None)
        if clause is not None and _script_str(node.child_by_field_name("source"), parsed) in PATH_MODULES:
            yield from _clause_bindings(clause, parsed)
        return
    val = node.child_by_field_name("value")
    if val is None or val.type != "call_expression" or parsed.text_of(val.child_by_field_name("function")) != "require":
        return
    args = val.child_by_field_name("arguments")
    if args is None or not args.named_children or _script_str(args.named_children[0], parsed) not in PATH_MODULES:
        return
    target = node.child_by_field_name("name") or node
    if target.type == "identifier":
        yield parsed.text_of(target) or "", MODULE_BINDING
    for i in target.named_children if target.type == "object_pattern" else ():
        k, v = parsed.text_of(i.child_by_field_name("key") or i), parsed.text_of(i.child_by_field_name("value") or i)
        yield v or "", k or ""


def _script_findings(parsed: ParsedFile) -> list[Finding]:
    if (calls := parsed.nodes_by_type.get("call_expression")) is None:
        return []
    kinds = ("import_statement", "variable_declarator") if "require" in parsed.text else ("import_statement",)
    bindings = dict(b for n in parsed.nodes_of(*kinds) for b in _script_bindings(n, parsed))
    if not (targets := _expand(bindings, SCRIPT_PATH_METHODS, frozenset({MODULE_BINDING, "posix", "win32"}))):
        return []
    return [
        Finding(parsed.path, line_of(n), CHECK_ID, Severity.ERROR, FINDING_MSG.format(c))
        for n, c, args in _matching_calls(parsed, calls, targets)
        if any(
            ((v := _script_str(a, parsed)) is not None and v not in TRIVIAL_LITERALS)
            or compact_str(parsed.text_of(a) or "") in SCRIPT_PATH_ANCHORS
            for a in args
        )
    ]


def check_path_ownership(parsed: ParsedFile) -> list[Finding]:
    text = parsed.text
    script_candidate = parsed.language in SCRIPT_LANGUAGES and "path" in text and ("join" in text or "resolve" in text)
    if (parsed.language != "python" and not script_candidate) or parsed.is_test or _is_statically_exempt(parsed):
        return []
    findings = (_python_findings if parsed.language == "python" else _script_findings)(parsed)
    return [] if findings and _is_contract_path_file(parsed.path) else findings


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Canonical Filesystem Paths",
    summary=(
        "Hardcoded filesystem path literals or __file__/__dirname anchors passed to pathlib, os.path, open, or "
        "JS/TS path.join/path.resolve outside a canonical paths module (paths.*, paths/, or contract path_files). "
        "Variable-only path calls, tests, migrations, and .d.ts files are exempt."
    ),
    run=check_path_ownership,
)
