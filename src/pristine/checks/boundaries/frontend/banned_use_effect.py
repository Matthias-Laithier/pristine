from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.frontend import jsx_nodes as jn
from pristine.checks.definitions import FileCheck
from pristine.clients.script_calls import imported_names, script_scopes
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import ParsedFile, line_of, subtree_nodes

CHECK_ID = "SAFE-20"
REACT_MODULES = frozenset({"react", "preact/hooks", "preact/compat"})
BANNED_EFFECTS = frozenset({"useEffect", "useLayoutEffect"})
OTHER_IMPORT_TOKENS = ("useEffect", "useLayoutEffect", "React")
USE_EFFECT_FIX = (
    "derive state during render, run side effects in event handlers, or use query/external-store primitives "
    "(useSyncExternalStore, TanStack Query, router loaders) — do NOT move side effects into the render body"
)


def _namespace_identifiers(parsed: ParsedFile, node: Node) -> Iterator[str]:
    for child in node.named_children:
        if child.type == "identifier" and (name := parsed.text_of(child)) is not None:
            yield name


def _use_effect_alias(parsed: ParsedFile, node: Node) -> str | None:
    if parsed.text_of(node.child_by_field_name("name")) not in BANNED_EFFECTS:
        return None
    return parsed.text_of(node.child_by_field_name("alias") or node.child_by_field_name("name"))


def _collect_import_bindings(parsed: ParsedFile, statement: Node, direct: set[str], namespaces: set[str]) -> None:
    for node in subtree_nodes(statement):
        if node.type == "import_specifier" and (alias := _use_effect_alias(parsed, node)) is not None:
            direct.add(alias)
        elif node.type in {"import_clause", "namespace_import"}:
            namespaces.update(_namespace_identifiers(parsed, node))


def _mentions_other_target(text: str) -> bool:
    return any(token in text for token in OTHER_IMPORT_TOKENS)


def _react_effect_bindings(parsed: ParsedFile) -> tuple[set[str], set[str], set[str], bool]:
    imported_direct: set[str] = set()
    namespaces: set[str] = set()
    other_imports: set[str] = set()
    has_react_import = False
    for statement in parsed.nodes_of("import_statement"):
        source = (parsed.text_of(statement.child_by_field_name("source")) or "").strip("\"'")
        if source in REACT_MODULES:
            has_react_import = True
            _collect_import_bindings(parsed, statement, imported_direct, namespaces)
        elif _mentions_other_target(parsed.text_of(statement) or ""):
            other_imports.update(imported_names(statement))
    return imported_direct, namespaces, other_imports, has_react_import


def _use_effect_calls(parsed: ParsedFile) -> Iterator[Finding]:
    imported_direct, namespaces, other_imports, has_react_import = _react_effect_bindings(parsed)
    has_context = has_react_import or jn.has_jsx(parsed)
    direct = imported_direct | (BANNED_EFFECTS - other_imports if has_context else set())
    all_namespaces = namespaces | (set() if "React" in other_imports else {"React"})
    qualified_targets = {f"{namespace}.{effect}" for namespace in all_namespaces for effect in BANNED_EFFECTS}
    scopes = script_scopes(parsed)
    for call in parsed.nodes_of("call_expression"):
        callee = jn.callee_text(parsed, call)
        if (callee in direct or callee in qualified_targets) and not scopes.is_shadowed(
            call, callee.split(".", 1)[0], include_imports=False
        ):
            yield Finding(
                parsed.path, line_of(call), CHECK_ID, Severity.ERROR, f"do not use '{callee}'; {USE_EFFECT_FIX}"
            )


def check_banned_use_effect(parsed: ParsedFile) -> list[Finding]:
    text = parsed.text
    if not jn.is_eligible(parsed, jn.SCRIPT_LANGUAGES_SET) or not ("useEffect" in text or "useLayoutEffect" in text):
        return []
    return list(_use_effect_calls(parsed))


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Banned useEffect and useLayoutEffect",
    summary=(
        "Calls to React useEffect and useLayoutEffect (direct, aliased from react/preact, or via React.*) in "
        "JS/TS/JSX/TSX. Derive state during render, handle actions in event handlers, or use query/external-store primitives."
    ),
    run=check_banned_use_effect,
)
