from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.reports.findings import Finding, Severity
from pristine.syntax.nodes import FUNCTION_KINDS
from pristine.syntax.parsing import ParsedFile, line_of, node_text

CHECK_ID = "STR-13"
JSX_LANGUAGES = ("tsx", "javascript")
JSX_KINDS = frozenset({"jsx_element", "jsx_self_closing_element", "jsx_fragment"})
REQUIRED_TEXT = dict.fromkeys(JSX_LANGUAGES, ("<",))
FIX = "move the inner component to module scope so React does not remount it and lose state on every render"


def _is_component_name(name: str | None) -> bool:
    return bool(name) and name[0].isupper() and any(character.islower() for character in name)


def _function_name(node: Node) -> str | None:
    if node.type == "function_declaration":
        return node_text(node.child_by_field_name("name"))
    parent = node.parent
    if parent is not None and parent.type == "variable_declarator":
        target = parent.child_by_field_name("name")
        return node_text(target) if target is not None and target.type == "identifier" else None
    return None


def _returns_jsx(function: Node) -> bool:
    body = function.child_by_field_name("body")
    if body is None:
        return False
    pending = [body]
    while pending:
        current = pending.pop()
        if current.type in JSX_KINDS:
            return True
        if current is not body and current.type in FUNCTION_KINDS:
            continue
        pending.extend(current.named_children)
    return False


def _component_name_if_rendered(node: Node) -> str | None:
    if node.type not in FUNCTION_KINDS:
        return None
    name = _function_name(node)
    return name if _is_component_name(name) and _returns_jsx(node) else None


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
        name = _function_name(node)
        if not _is_component_name(name) or not _returns_jsx(node):
            continue
        parent_name = _enclosing_component_name(node)
        if parent_name is not None:
            message = f"component '{name}' is defined inside '{parent_name}'; {FIX}"
            yield Finding(parsed.path, line_of(node), CHECK_ID, Severity.ERROR, message)


def check_nested_components(parsed: ParsedFile) -> list[Finding]:
    if parsed.language not in JSX_LANGUAGES:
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
