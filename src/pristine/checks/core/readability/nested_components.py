lazy from tree_sitter import Node

from pristine.checks.boundaries.frontend.jsx_nodes import unwrap_hoc_holder
from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.reports.findings import Finding, Severity
from pristine.syntax.nodes import FUNCTION_KINDS
from pristine.syntax.parsing import JSX_KINDS, ParsedFile, line_of, returns_jsx, script_function_name

CHECK_ID = "STR-13"
JSX_LANGUAGES = ("tsx", "javascript")
REQUIRED_TEXT = dict.fromkeys(JSX_LANGUAGES, ("<",))
MIN_NESTED_FUNCTIONS = 2
FIX = "move the inner component to module scope so React does not remount it and lose state on every render"


def _is_component_name(name: str | None) -> bool:
    return bool(name) and name[0].isupper() and any(character.islower() for character in name)


def _component_name(node: Node, cache: dict[int, str | None]) -> str | None:
    if (key := node.id) in cache:
        return cache[key]
    if node.type not in FUNCTION_KINDS:
        cache[key] = None
        return None
    name = script_function_name(node)
    if _is_component_name(name) and returns_jsx(node):
        result: str | None = name
    elif (holder := unwrap_hoc_holder(node)) is not None and holder.type == "export_statement" and returns_jsx(node):
        result = "default"
    else:
        result = None
    cache[key] = result
    return result


def _enclosing_component_name(node: Node, cache: dict[int, str | None]) -> str | None:
    holder = node.parent
    while holder is not None:
        if holder.type in FUNCTION_KINDS and (name := _component_name(holder, cache)) is not None:
            return name
        holder = holder.parent
    return None


def check_nested_components(parsed: ParsedFile) -> list[Finding]:
    by_type = parsed.nodes_by_type
    if parsed.language not in JSX_LANGUAGES or not any(by_type.get(kind) for kind in JSX_KINDS):
        return []
    functions = parsed.nodes_of("function_declaration", "arrow_function", "function_expression")
    if len(functions) < MIN_NESTED_FUNCTIONS:
        return []
    cache: dict[int, str | None] = {}
    findings: list[Finding] = []
    for node in functions:
        name = script_function_name(node)
        if not _is_component_name(name) or not returns_jsx(node):
            continue
        cache[node.id] = name
        if (parent_name := _enclosing_component_name(node, cache)) is not None:
            findings.append(
                Finding(
                    parsed.path,
                    line_of(node),
                    CHECK_ID,
                    Severity.ERROR,
                    f"component '{name}' is defined inside '{parent_name}'; {FIX}",
                )
            )
    return findings


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Nested React Components",
    summary=(
        "PascalCase React components defined inside another React component in TSX/JSX, which remount and drop "
        "state on every parent render."
    ),
    run=requiring(mentions_any(REQUIRED_TEXT), check_nested_components),
)
