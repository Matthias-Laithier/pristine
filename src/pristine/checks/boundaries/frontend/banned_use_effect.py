from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.clients.script_calls import ScriptScopes, imported_names
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import JSX_KINDS, ParsedFile, all_nodes, line_of, node_text

CHECK_ID = "SAFE-20"
DECLARATION_SUFFIXES = (".d.ts", ".d.mts", ".d.cts")
REACT_MODULES = frozenset({"react", "preact/hooks", "preact/compat"})
BANNED_EFFECTS = frozenset({"useEffect", "useLayoutEffect"})
REQUIRED_TEXT = dict.fromkeys(SCRIPT_LANGUAGES, ("useEffect", "useLayoutEffect"))
USE_EFFECT_FIX = (
    "derive state during render, run side effects in event handlers, or use query/external-store primitives "
    "(useSyncExternalStore, TanStack Query, router loaders)"
)


def _react_effect_bindings(parsed: ParsedFile) -> tuple[set[str], set[str], set[str], bool]:
    imported_direct: set[str] = set()
    namespaces: set[str] = set()
    other_imports: set[str] = set()
    has_react_import = False
    for statement in parsed.nodes_of("import_statement"):
        source = (node_text(statement.child_by_field_name("source")) or "").strip("\"'")
        if source in REACT_MODULES:
            has_react_import = True
            _collect_import_bindings(statement, imported_direct, namespaces)
        else:
            other_imports.update(imported_names(statement))
    return imported_direct, namespaces, other_imports, has_react_import


def _namespace_identifiers(node: Node) -> Iterator[str]:
    for child in node.named_children:
        name = node_text(child) if child.type == "identifier" else None
        if name is not None:
            yield name


def _use_effect_alias(node: Node) -> str | None:
    original = node_text(node.child_by_field_name("name"))
    return (
        node_text(node.child_by_field_name("alias") or node.child_by_field_name("name"))
        if original in BANNED_EFFECTS
        else None
    )


def _collect_import_bindings(statement: Node, direct: set[str], namespaces: set[str]) -> None:
    for node in all_nodes(statement):
        if node.type == "import_specifier" and (alias := _use_effect_alias(node)) is not None:
            direct.add(alias)
        elif node.type in {"import_clause", "namespace_import"}:
            namespaces.update(_namespace_identifiers(node))


def _use_effect_calls(parsed: ParsedFile) -> Iterator[Finding]:
    imported_direct, namespaces, other_imports, has_react_import = _react_effect_bindings(parsed)
    has_context = has_react_import or bool(parsed.nodes_of(*JSX_KINDS))
    direct = imported_direct | (BANNED_EFFECTS - other_imports if has_context else set())
    all_namespaces = namespaces | (set() if "React" in other_imports else {"React"})
    qualified_targets = {f"{namespace}.{effect}" for namespace in all_namespaces for effect in BANNED_EFFECTS}
    scopes = ScriptScopes()
    for call in parsed.nodes_of("call_expression"):
        callee = callee_of(call)
        if (callee in direct or callee in qualified_targets) and not scopes.is_shadowed(
            call, callee.split(".", 1)[0], include_imports=False
        ):
            message = f"do not use '{callee}'; {USE_EFFECT_FIX}"
            yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.ERROR, message)


def check_banned_use_effect(parsed: ParsedFile) -> list[Finding]:
    if parsed.language not in SCRIPT_LANGUAGES or parsed.path.endswith(DECLARATION_SUFFIXES):
        return []
    return list(_use_effect_calls(parsed))


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Banned useEffect and useLayoutEffect",
    summary=(
        "Calls to React useEffect and useLayoutEffect (direct, aliased from react/preact, or via React.*) in "
        "JS/TS/JSX/TSX. Derive state during render, handle actions in event handlers, or use query/external-store primitives."
    ),
    run=requiring(mentions_any(REQUIRED_TEXT), check_banned_use_effect),
)
