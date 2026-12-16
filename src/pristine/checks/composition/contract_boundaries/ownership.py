import ast
import re

from pristine.checks.composition.ast_names import dotted_name as _dotted_expr
from pristine.contract.loading import matches_glob
from pristine.contract.schema import OwnershipRule
from pristine.imports.edges import SourceFile
from pristine.imports.python_imports import python_external_imports
from pristine.imports.repository.session import parsed_ast
from pristine.imports.script_imports.specifiers import script_external_imports
from pristine.reports.findings import Finding, Severity

CHECK_ID = "DEP-7"
PYTHON_SUFFIX = ".py"
FUNCTION_PREFIX_WINDOW = 32
WHITESPACE = re.compile(r"\s+")
SCRIPT_STRIP = re.compile(
    r"//[^\n]*|/\*.*?\*/|'(?:\\.|[^'\\\n])*'|\"(?:\\.|[^\"\\\n])*\"|`(?:\\.|[^`\\])*`",
    re.DOTALL,
)
SCRIPT_NAMED_IMPORTS = re.compile(r"\bimport\s*\{([^}]+)\}")
SCRIPT_ALIAS = re.compile(r"\b([A-Za-z_$][\w$]*)\s+as\s+([A-Za-z_$][\w$]*)")
SCRIPT_CALL = re.compile(r"(?<![.\w$])([A-Za-z_$][\w$]*(?:\s*\.\s*[A-Za-z_$][\w$]*)*)\s*\(")
FUNCTION_DECLARATION_PREFIX = re.compile(r"\bfunction\s*\*?\s*$")


def module_matches(imported: str, forbidden: str) -> bool:
    return imported == forbidden or imported.startswith((f"{forbidden}.", f"{forbidden}/"))


def external_imports(source: SourceFile) -> list[tuple[str, int]]:
    if source.path.endswith(PYTHON_SUFFIX):
        return python_external_imports(source.text)
    return script_external_imports(source.text)


def _record_import(node: ast.AST, bindings: dict[str, str]) -> None:
    if isinstance(node, ast.Import):
        for alias in node.names:
            local = alias.asname or alias.name.split(".")[0]
            bindings[local] = alias.name if alias.asname is not None else local
        return
    if not isinstance(node, ast.ImportFrom) or node.level != 0 or node.module is None:
        return
    for alias in node.names:
        if alias.name != "*":
            bindings[alias.asname or alias.name] = f"{node.module}.{alias.name}"


def _matches_python_call(raw: str, resolved: str, target: str, *, is_bound: bool) -> bool:
    if target in {raw, resolved}:
        return True
    return "." not in target and is_bound and resolved.endswith(f".{target}")


def _python_calls(path: str, text: str) -> list[tuple[str, str, bool, int]]:
    tree = parsed_ast(path, text)
    if tree is None:
        return []
    bindings: dict[str, str] = {}
    calls: list[ast.Call] = []
    for node in ast.walk(tree):
        if isinstance(node, ast.Call):
            calls.append(node)
        elif isinstance(node, (ast.Import, ast.ImportFrom)):
            _record_import(node, bindings)
    found: list[tuple[str, str, bool, int]] = []
    for node in calls:
        raw = _dotted_expr(node.func)
        if raw is None:
            continue
        head, dot, rest = raw.partition(".")
        is_bound = head in bindings
        resolved = bindings[head] + dot + rest if is_bound else raw
        found.append((raw, resolved, is_bound, node.lineno))
    return sorted(found, key=lambda item: (item[3], item[0]))


def _preserve_newlines(match: re.Match[str]) -> str:
    return "\n" * match.group(0).count("\n")


def _script_aliases(text: str) -> dict[str, str]:
    aliases: dict[str, str] = {}
    for block in SCRIPT_NAMED_IMPORTS.finditer(text):
        for pair in SCRIPT_ALIAS.finditer(block.group(1)):
            aliases[pair.group(2)] = pair.group(1)
    return aliases


def _script_calls(text: str) -> list[tuple[str, str, bool, int]]:
    cleaned = SCRIPT_STRIP.sub(_preserve_newlines, text)
    aliases = _script_aliases(cleaned)
    found: list[tuple[str, str, bool, int]] = []
    line = 1
    last_pos = 0
    for match in SCRIPT_CALL.finditer(cleaned):
        start = match.start()
        line += cleaned.count("\n", last_pos, start)
        last_pos = start
        if FUNCTION_DECLARATION_PREFIX.search(cleaned, max(0, start - FUNCTION_PREFIX_WINDOW), start):
            continue
        raw = WHITESPACE.sub("", match.group(1))
        head, dot, rest = raw.partition(".")
        is_bound = head in aliases
        resolved = aliases[head] + dot + rest if is_bound else raw
        found.append((raw, resolved, is_bound, line))
    return found


def _ownership_message(kind: str, name: str, rule: OwnershipRule) -> str:
    owners = ", ".join(rule.only_in)
    suffix = f"; {rule.reason}" if rule.reason else ""
    return f"ownership violation: {kind} '{name}' is restricted to {owners}{suffix}"


def _import_ownership_findings(source: SourceFile, rules: list[OwnershipRule]) -> list[Finding]:
    import_rules = [rule for rule in rules if rule.imports]
    if not import_rules:
        return []
    return [
        Finding(source.path, line, CHECK_ID, Severity.ERROR, _ownership_message("import", imported, rule))
        for imported, line in external_imports(source)
        for rule in import_rules
        if any(module_matches(imported, pattern) for pattern in rule.imports)
    ]


def _call_ownership_findings(source: SourceFile, rules: list[OwnershipRule]) -> list[Finding]:
    call_rules = [rule for rule in rules if rule.calls]
    if not call_rules:
        return []
    if source.text.isascii() and not any(
        target.rsplit(".", 1)[-1] in source.text for rule in call_rules for target in rule.calls
    ):
        return []
    calls = (
        _python_calls(source.path, source.text) if source.path.endswith(PYTHON_SUFFIX) else _script_calls(source.text)
    )
    return [
        Finding(source.path, line, CHECK_ID, Severity.ERROR, _ownership_message("call", target, rule))
        for raw, resolved, is_bound, line in calls
        for rule in call_rules
        for target in rule.calls
        if _matches_python_call(raw, resolved, target, is_bound=is_bound)
    ]


def _file_ownership_findings(
    source: SourceFile, rules: tuple[OwnershipRule, ...], rel_paths: dict[str, str]
) -> list[Finding]:
    rel = rel_paths[source.path]
    active = [rule for rule in rules if not any(matches_glob(rel, pattern) for pattern in rule.only_in)]
    if not active:
        return []
    return [*_import_ownership_findings(source, active), *_call_ownership_findings(source, active)]


def ownership_findings(
    sources: dict[str, SourceFile], checked: set[str], rules: tuple[OwnershipRule, ...], rel_paths: dict[str, str]
) -> list[Finding]:
    if not rules:
        return []
    return [
        finding
        for path in sorted(checked)
        if (source := sources.get(path)) is not None
        for finding in _file_ownership_findings(source, rules, rel_paths)
    ]
