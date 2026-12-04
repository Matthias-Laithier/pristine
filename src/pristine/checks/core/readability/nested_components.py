from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.frontend import unwrap_hoc_holder
from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.reports.findings import Finding, Severity
from pristine.syntax.nodes import FUNCTION_KINDS
from pristine.syntax.parsing import JSX_KINDS, ParsedFile, line_of, returns_jsx, script_function_name

CHECK_ID = "STR-13"
JSX_LANGUAGES = ("tsx", "javascript")
REQUIRED_TEXT = dict.fromkeys(JSX_LANGUAGES, ("<",))
FIX = "move the inner component to module scope so React does not remount it and lose state on every render"


def _is_component_name(name: str | None) -> bool:
    return bool(name) and name[0].isupper() and any(character.islower() for character in name)


def _component_name_if_rendered(node: Node) -> str | None:
    if node.type not in FUNCTION_KINDS:
        return None
    name = script_function_name(node)
    if _is_component_name(name) and returns_jsx(node):
        return name
    holder = unwrap_hoc_holder(node)
    if holder is not None and holder.type == "export_statement" and returns_jsx(node):
        return "default"
    return None


def _enclosing_component_name(node: Node) -> str | None:
    holder = node.parent
    while holder is not None:
        name = _component_name_if_rendered(holder)
        if name is not None:
            return name
        holder = holder.parent
    return None


def _nested_components(parsed: ParsedFile) -> Iterator[Finding]:
    for node in parsed.nodes_of("function_declaration", "arrow_function", "function_expression"):
        name = script_function_name(node)
        if not _is_component_name(name) or not returns_jsx(node):
            continue
        parent_name = _enclosing_component_name(node)
        if parent_name is not None:
            message = f"component '{name}' is defined inside '{parent_name}'; {FIX}"
            yield Finding(parsed.path, line_of(node), CHECK_ID, Severity.ERROR, message)


def check_nested_components(parsed: ParsedFile) -> list[Finding]:
    if parsed.language not in JSX_LANGUAGES or not parsed.nodes_of(*JSX_KINDS):
        return []
    return list(_nested_components(parsed))


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Nested React Components",
    summary=(
        "PascalCase React components defined inside another React component in TSX/JSX, which remount and drop "
        "state on every parent render."
    ),
    run=requiring(mentions_any(REQUIRED_TEXT), check_nested_components),
)
