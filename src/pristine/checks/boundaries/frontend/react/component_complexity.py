from collections.abc import Iterator
from pathlib import PurePath

lazy from tree_sitter import Node

from pristine.checks.boundaries.frontend.jsx_nodes import unwrap_hoc_holder
from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.files.path_roles import is_test_path
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.calls import callee_of
from pristine.syntax.nodes import FUNCTION_KINDS
from pristine.syntax.parsing import (
    JSX_KINDS,
    ParsedFile,
    line_of,
    owned_nodes,
    returns_jsx,
    script_function_name,
)

CHECK_ID = "STR-18"
DECLARATION_SUFFIXES = (".d.ts", ".d.mts", ".d.cts")
HOOK_PREFIX_LENGTH = 3
STATE_WARNING_THRESHOLD = 5
STATE_ERROR_THRESHOLD = 7
USE_STATE_CALLEES = frozenset({"useState", "React.useState"})
REQUIRED_TEXT = dict.fromkeys(SCRIPT_LANGUAGES, ("useState", "?"))
STATE_FIX = "consolidate related state into useReducer, a single discriminated-union state object, or a form library"
TERNARY_FIX = "extract conditional JSX into early returns or a helper"


def _is_custom_hook(name: str) -> bool:
    return len(name) > HOOK_PREFIX_LENGTH and name.startswith("use") and name[HOOK_PREFIX_LENGTH].isupper()


def _component_or_hook_label(node: Node) -> str | None:
    name = script_function_name(node)
    if name is not None and name:
        is_component = name[0].isupper() and any(ch.islower() for ch in name)
        return name if is_component or _is_custom_hook(name) else None
    holder = unwrap_hoc_holder(node)
    if holder is not None and holder.type == "export_statement" and returns_jsx(node):
        return "<default export>"
    return None


def _count_direct_use_state(function: Node) -> int:
    body = function.child_by_field_name("body")
    if body is None or body.type in FUNCTION_KINDS:
        return 0
    return sum(
        1
        for node in (body, *owned_nodes(body, FUNCTION_KINDS))
        if node.type == "call_expression" and callee_of(node) in USE_STATE_CALLEES
    )


def _state_soup_findings(parsed: ParsedFile) -> Iterator[Finding]:
    for node in parsed.nodes_of("function_declaration", "arrow_function", "function_expression"):
        label = _component_or_hook_label(node)
        if label is None:
            continue
        count = _count_direct_use_state(node)
        if count < STATE_WARNING_THRESHOLD:
            continue
        severity = Severity.ERROR if count >= STATE_ERROR_THRESHOLD else Severity.WARNING
        message = f"component or hook '{label}' has {count} useState calls; {STATE_FIX}"
        yield Finding(parsed.path, line_of(node), CHECK_ID, severity, message)


def _has_ternary_ancestor(node: Node) -> bool:
    holder = node.parent
    while holder is not None and holder.type not in FUNCTION_KINDS:
        if holder.type == "ternary_expression":
            return True
        holder = holder.parent
    return False


def _branch_has_jsx(branch: Node | None) -> bool:
    if branch is None or branch.type in FUNCTION_KINDS:
        return False
    return branch.type in JSX_KINDS or any(node.type in JSX_KINDS for node in owned_nodes(branch, FUNCTION_KINDS))


def _nested_jsx_ternary_findings(parsed: ParsedFile) -> Iterator[Finding]:
    for ternary in parsed.nodes_of("ternary_expression"):
        if not _has_ternary_ancestor(ternary):
            continue
        consequence = ternary.child_by_field_name("consequence")
        alternative = ternary.child_by_field_name("alternative")
        if _branch_has_jsx(consequence) or _branch_has_jsx(alternative):
            message = f"nested JSX ternary expression; {TERNARY_FIX}"
            yield Finding(parsed.path, line_of(ternary), CHECK_ID, Severity.WARNING, message)


def check_component_complexity(parsed: ParsedFile) -> list[Finding]:
    if parsed.language not in SCRIPT_LANGUAGES or parsed.path.endswith(DECLARATION_SUFFIXES):
        return []
    if is_test_path(PurePath(parsed.path)):
        return []
    findings: list[Finding] = []
    if "useState" in parsed.text:
        findings.extend(_state_soup_findings(parsed))
    if parsed.nodes_of(*JSX_KINDS):
        findings.extend(_nested_jsx_ternary_findings(parsed))
    return sorted(findings, key=lambda finding: finding.line)


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="React Component State Soup and Nested JSX Ternaries",
    summary=(
        "PascalCase React components or custom use* hooks with 5+ (warning) or 7+ (error) direct useState / "
        "React.useState calls, and nested ternary expressions whose branches contain JSX in JS/TS/JSX/TSX. "
        "Tests and .d.ts are exempt."
    ),
    run=requiring(mentions_any(REQUIRED_TEXT), check_component_complexity),
)
