from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.frontend import jsx_nodes as jn
from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import ParsedFile, line_of

CHECK_ID = "SAFE-22"
INSPECTED_TAGS = frozenset({"div", "span", "img", "a", "button"})
NON_SEMANTIC_CLICK_TAGS = frozenset({"div", "span"})
INTERACTIVE_TAGS = frozenset({"a", "button"})
PRESENTATIONAL_ROLES = frozenset({"presentation", "none"})
KEYBOARD_HANDLERS = frozenset({"onKeyDown", "onKeyUp", "onKeyPress"})
PLACEHOLDER_HREFS = frozenset({"", "#"})
CLICK_FIX = "use '<button type=\"button\">' instead of a clickable non-semantic element"
ALT_FIX = 'provide descriptive alt text or alt="" for decorative images'
ANCHOR_FIX = "use '<button type=\"button\">' for actions or provide a real 'href'"
NESTED_INTERACTIVE_MSG = (
    "nested interactive '<{child}>' inside '<{parent}>' breaks accessibility and causes HTML/hydration errors"
)
FORM_BUTTON_TYPE_MSG = (
    '<button> inside <form> without explicit type= defaults to type="submit"; specify type="button" or type="submit"'
)


def _string_attribute_value(parsed: ParsedFile, value: Node | None) -> str | None:
    if value is None:
        return None
    if value.type == "string":
        return (parsed.text_of(value) or "").strip("\"'")
    if value.type == "jsx_expression" and len(parts := jn.non_comment_children(value)) == 1:
        inner = parts[0]
        if inner.type in {"string", "template_string"}:
            return (parsed.text_of(inner) or "").strip("\"'`")
    return None


def _is_nullish_attr(parsed: ParsedFile, value: Node | None) -> bool:
    if value is None or value.type != "jsx_expression" or len(parts := jn.non_comment_children(value)) != 1:
        return False
    inner = parts[0]
    while inner.type == "parenthesized_expression" and (inner_parts := jn.non_comment_children(inner)):
        inner = inner_parts[0]
    return inner.type in {"null", "undefined"} or parsed.text_of(inner) in {"null", "undefined"}


def _is_stop_propagation_only(parsed: ParsedFile, handler: Node | None) -> bool:
    if handler is None or handler.type != "jsx_expression" or len(parts := jn.non_comment_children(handler)) != 1:
        return False
    inner = parts[0]
    if (
        inner.type not in {"arrow_function", "function_expression"}
        or (body := inner.child_by_field_name("body")) is None
    ):
        return False
    if body.type == "statement_block":
        stmts = jn.non_comment_children(body)
        if len(stmts) != 1 or stmts[0].type != "expression_statement":
            return False
        expr_parts = jn.non_comment_children(stmts[0])
        expr = expr_parts[0] if expr_parts else None
    else:
        expr = body
    if expr is None or expr.type != "call_expression":
        return False
    return (parsed.text_of(expr.child_by_field_name("function")) or "").endswith(".stopPropagation")


def _is_placeholder_href(parsed: ParsedFile, value: Node | None) -> bool:
    text = _string_attribute_value(parsed, value)
    if text is None:
        return False
    stripped = text.strip().lower()
    return stripped in PLACEHOLDER_HREFS or stripped.startswith("javascript:")


def _is_non_semantic_clickable(parsed: ParsedFile, tag: str, attrs: dict[str, Node | None]) -> bool:
    if tag not in NON_SEMANTIC_CLICK_TAGS or "onClick" not in attrs:
        return False
    if _string_attribute_value(parsed, attrs.get("role")) in PRESENTATIONAL_ROLES:
        return False
    missing_semantics = "role" not in attrs or KEYBOARD_HANDLERS.isdisjoint(attrs)
    return missing_semantics and not _is_stop_propagation_only(parsed, attrs["onClick"])


def _might_flag_element(parsed: ParsedFile, tag: str, element: Node) -> bool:
    if tag not in INSPECTED_TAGS:
        return False
    elem_text = parsed.text_of(element) or ""
    if tag in NON_SEMANTIC_CLICK_TAGS and "onClick" not in elem_text:
        return False
    if tag == "a" and "href" not in elem_text and "onClick" not in elem_text:
        return False
    return not jn.has_spread_props(element)


def _ancestor_tag(parsed: ParsedFile, element: Node, target_tags: frozenset[str]) -> str | None:
    holder = element.parent
    if holder is not None and holder.type == "jsx_element":
        holder = holder.parent
    while holder is not None:
        opening = holder.child_by_field_name("open_tag") if holder.type == "jsx_element" else None
        if opening is not None and (ptag := jn.tag_name(opening, parsed)) in target_tags:
            return ptag
        holder = holder.parent
    return None


def _structural_element_finding(parsed: ParsedFile, tag: str, element: Node) -> Finding | None:
    if tag in INTERACTIVE_TAGS and (outer := _ancestor_tag(parsed, element, INTERACTIVE_TAGS)) is not None:
        msg = NESTED_INTERACTIVE_MSG.format(child=tag, parent=outer)
        return Finding(parsed.path, line_of(element), CHECK_ID, Severity.ERROR, msg)
    if tag == "button" and not jn.has_spread_props(element):
        attrs = jn.jsx_attributes(element, parsed)
        if "type" not in attrs and _ancestor_tag(parsed, element, frozenset({"form"})) is not None:
            return Finding(parsed.path, line_of(element), CHECK_ID, Severity.WARNING, FORM_BUTTON_TYPE_MSG)
    return None


def _element_finding(parsed: ParsedFile, element: Node) -> Finding | None:
    tag = jn.tag_name(element, parsed)
    if (structural := _structural_element_finding(parsed, tag, element)) is not None:
        return structural
    if tag == "button" or not _might_flag_element(parsed, tag, element):
        return None
    attrs = {name: val for name, val in jn.jsx_attributes(element, parsed).items() if not _is_nullish_attr(parsed, val)}
    if _is_non_semantic_clickable(parsed, tag, attrs):
        msg = f"clickable '<{tag}>' lacks role and keyboard handler; {CLICK_FIX}"
        return Finding(parsed.path, line_of(element), CHECK_ID, Severity.ERROR, msg)
    if tag == "img" and "alt" not in attrs:
        return Finding(
            parsed.path, line_of(element), CHECK_ID, Severity.ERROR, f"'<img>' is missing an 'alt' attribute; {ALT_FIX}"
        )
    if tag == "a" and (
        ("href" in attrs and _is_placeholder_href(parsed, attrs["href"]))
        or ("onClick" in attrs and "href" not in attrs)
    ):
        msg = f"anchor used as a button or placeholder link; {ANCHOR_FIX}"
        return Finding(parsed.path, line_of(element), CHECK_ID, Severity.ERROR, msg)
    return None


def _accessibility_findings(parsed: ParsedFile) -> Iterator[Finding]:
    for element in jn.jsx_openings(parsed):
        if (finding := _element_finding(parsed, element)) is not None:
            yield finding


def check_jsx_accessibility(parsed: ParsedFile) -> list[Finding]:
    text = parsed.text
    if (
        not jn.is_eligible(parsed, jn.JSX_LANGUAGES)
        or "<" not in text
        or not ("onClick" in text or "img" in text or "href" in text or "<button" in text or "<a" in text)
    ):
        return []
    return list(_accessibility_findings(parsed))


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="JSX Accessibility and Semantic Elements",
    summary=(
        "Non-semantic clickable <div>/<span> without role and keyboard handler, <img> without alt, and <a> "
        "used with placeholder/javascript: href or onClick without href in TSX/JSX. Elements spreading props are exempt."
    ),
    run=check_jsx_accessibility,
)
