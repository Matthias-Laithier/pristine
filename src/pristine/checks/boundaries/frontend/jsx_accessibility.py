from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.frontend.jsx_nodes import (
    JSX_OPENING_KINDS,
    has_spread_props,
    jsx_attributes,
    non_comment_children,
    tag_name,
)
from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import ParsedFile, line_of, node_text

CHECK_ID = "SAFE-22"
JSX_LANGUAGES = ("tsx", "javascript")
NON_SEMANTIC_CLICK_TAGS = frozenset({"div", "span"})
PRESENTATIONAL_ROLES = frozenset({"presentation", "none"})
KEYBOARD_HANDLERS = frozenset({"onKeyDown", "onKeyUp", "onKeyPress"})
PLACEHOLDER_HREFS = frozenset({"", "#"})
REQUIRED_TEXT = dict.fromkeys(JSX_LANGUAGES, ("<",))
CLICK_FIX = "use '<button type=\"button\">' instead of a clickable non-semantic element"
ALT_FIX = 'provide descriptive alt text or alt="" for decorative images'
ANCHOR_FIX = "use '<button type=\"button\">' for actions or provide a real 'href'"


def _string_attribute_value(value: Node | None) -> str | None:
    if value is None:
        return None
    if value.type == "string":
        return (node_text(value) or "").strip("\"'")
    if value.type == "jsx_expression" and len(parts := non_comment_children(value)) == 1:
        inner = parts[0]
        if inner.type in {"string", "template_string"}:
            return (node_text(inner) or "").strip("\"'`")
    return None


def _is_nullish_attr(value: Node | None) -> bool:
    if value is None or value.type != "jsx_expression" or len(parts := non_comment_children(value)) != 1:
        return False
    inner = parts[0]
    while inner.type == "parenthesized_expression" and (inner_parts := non_comment_children(inner)):
        inner = inner_parts[0]
    return inner.type in {"null", "undefined"} or node_text(inner) in {"null", "undefined"}


def _is_stop_propagation_only(handler: Node | None) -> bool:
    if handler is None or handler.type != "jsx_expression" or len(parts := non_comment_children(handler)) != 1:
        return False
    inner = parts[0]
    if (
        inner.type not in {"arrow_function", "function_expression"}
        or (body := inner.child_by_field_name("body")) is None
    ):
        return False
    if body.type == "statement_block":
        stmts = non_comment_children(body)
        if len(stmts) != 1 or stmts[0].type != "expression_statement":
            return False
        expr_parts = non_comment_children(stmts[0])
        expr = expr_parts[0] if expr_parts else None
    else:
        expr = body
    if expr is None or expr.type != "call_expression":
        return False
    callee = node_text(expr.child_by_field_name("function")) or ""
    return callee.endswith(".stopPropagation")


def _is_placeholder_href(value: Node | None) -> bool:
    text = _string_attribute_value(value)
    if text is None:
        return False
    stripped = text.strip().lower()
    return stripped in PLACEHOLDER_HREFS or stripped.startswith("javascript:")


def _is_non_semantic_clickable(tag: str, attrs: dict[str, Node | None]) -> bool:
    if tag not in NON_SEMANTIC_CLICK_TAGS or "onClick" not in attrs:
        return False
    if _string_attribute_value(attrs.get("role")) in PRESENTATIONAL_ROLES:
        return False
    missing_semantics = "role" not in attrs or KEYBOARD_HANDLERS.isdisjoint(attrs)
    return missing_semantics and not _is_stop_propagation_only(attrs["onClick"])


def _element_finding(parsed: ParsedFile, element: Node) -> Finding | None:
    if has_spread_props(element):
        return None
    tag = tag_name(element)
    attrs = {name: val for name, val in jsx_attributes(element).items() if not _is_nullish_attr(val)}
    if _is_non_semantic_clickable(tag, attrs):
        message = f"clickable '<{tag}>' lacks role and keyboard handler; {CLICK_FIX}"
        return Finding(parsed.path, line_of(element), CHECK_ID, Severity.ERROR, message)
    if tag == "img" and "alt" not in attrs:
        return Finding(
            parsed.path, line_of(element), CHECK_ID, Severity.ERROR, f"'<img>' is missing an 'alt' attribute; {ALT_FIX}"
        )
    if tag == "a" and (
        ("href" in attrs and _is_placeholder_href(attrs["href"])) or ("onClick" in attrs and "href" not in attrs)
    ):
        return Finding(
            parsed.path,
            line_of(element),
            CHECK_ID,
            Severity.ERROR,
            f"anchor used as a button or placeholder link; {ANCHOR_FIX}",
        )
    return None


def _accessibility_findings(parsed: ParsedFile) -> Iterator[Finding]:
    for element in parsed.nodes_of(*JSX_OPENING_KINDS):
        finding = _element_finding(parsed, element)
        if finding is not None:
            yield finding


def check_jsx_accessibility(parsed: ParsedFile) -> list[Finding]:
    if parsed.language not in JSX_LANGUAGES:
        return []
    return list(_accessibility_findings(parsed))


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="JSX Accessibility and Semantic Elements",
    summary=(
        "Non-semantic clickable <div>/<span> without role and keyboard handler, <img> without alt, and <a> "
        "used with placeholder/javascript: href or onClick without href in TSX/JSX. Elements spreading props are exempt."
    ),
    run=requiring(mentions_any(REQUIRED_TEXT), check_jsx_accessibility),
)
