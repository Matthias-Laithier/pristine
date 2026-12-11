from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.frontend import jsx_nodes as jn
from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding, Severity
from pristine.syntax.nodes import FUNCTION_KINDS
from pristine.syntax.parsing import JSX_KINDS, ParsedFile, line_of, owned_nodes

CHECK_ID = "STR-18"
STATE_WARNING_THRESHOLD = 5
STATE_ERROR_THRESHOLD = 7
BOOL_PROPS_WARNING_THRESHOLD = 4
BOOL_PROPS_ERROR_THRESHOLD = 6
MIN_NESTED_TERNARIES = 2
USE_STATE_CALLEES = frozenset({"useState", "React.useState"})
BOOL_UNION_PARTS = frozenset({"boolean", "undefined"})
STATE_FIX = "consolidate related state into useReducer, a single discriminated-union state object, or a form library"
TERNARY_FIX = "extract conditional JSX into early returns or a helper"
BOOL_PROPS_FIX = (
    "boolean prop explosion creates invalid state combinations; "
    "replace mutually exclusive flags with a discriminated union 'variant' prop"
)


def _state_soup_findings(parsed: ParsedFile) -> Iterator[Finding]:
    counts: dict[int, int] = {}
    fns: dict[int, Node] = {}
    for call in parsed.nodes_of("call_expression"):
        if jn.callee_text(parsed, call) not in USE_STATE_CALLEES:
            continue
        fn = jn.enclosing_body_function(call)
        if fn is None or fn.type not in jn.SCRIPT_FN_KINDS:
            continue
        counts[fn.id] = counts.get(fn.id, 0) + 1
        fns[fn.id] = fn
    for fn_id, count in counts.items():
        if count < STATE_WARNING_THRESHOLD:
            continue
        fn = fns[fn_id]
        label, _, _ = jn.scope_role(parsed, fn, require_jsx_for_named=False)
        if label is None:
            continue
        severity = Severity.ERROR if count >= STATE_ERROR_THRESHOLD else Severity.WARNING
        msg = f"component or hook '{label}' has {count} useState calls; {STATE_FIX}"
        yield Finding(parsed.path, line_of(fn), CHECK_ID, severity, msg)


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
    ternaries = parsed.nodes_of("ternary_expression")
    if len(ternaries) < MIN_NESTED_TERNARIES:
        return
    for ternary in ternaries:
        if not _has_ternary_ancestor(ternary):
            continue
        consequence = ternary.child_by_field_name("consequence")
        alternative = ternary.child_by_field_name("alternative")
        if _branch_has_jsx(consequence) or _branch_has_jsx(alternative):
            yield Finding(
                parsed.path,
                line_of(ternary),
                CHECK_ID,
                Severity.WARNING,
                f"nested JSX ternary expression; {TERNARY_FIX}",
            )


def _is_optional_boolean_prop(parsed: ParsedFile, prop: Node) -> bool:
    if not any(child.type == "?" for child in prop.children):
        return False
    ann = prop.child_by_field_name("type")
    if ann is None or ann.named_child_count != 1 or (ty := ann.named_child(0)) is None:
        return False
    if ty.type == "predefined_type":
        return parsed.text_of(ty) == "boolean"
    if ty.type != "union_type":
        return False
    parts = [parsed.text_of(c) or "" for c in jn.non_comment_children(ty)]
    return "boolean" in parts and all(part in BOOL_UNION_PARTS for part in parts)


def _props_targets(parsed: ParsedFile) -> Iterator[tuple[Node, str, Node]]:
    for decl in parsed.nodes_of("interface_declaration"):
        name = parsed.text_of(decl.child_by_field_name("name")) or ""
        body = decl.child_by_field_name("body")
        if name.endswith("Props") and body is not None:
            yield decl, name, body
    for decl in parsed.nodes_of("type_alias_declaration"):
        name = parsed.text_of(decl.child_by_field_name("name")) or ""
        val = decl.child_by_field_name("value")
        if name.endswith("Props") and val is not None and val.type == "object_type":
            yield decl, name, val


def _boolean_props_findings(parsed: ParsedFile) -> Iterator[Finding]:
    for decl, name, body in _props_targets(parsed):
        count = sum(
            1
            for child in body.named_children
            if child.type == "property_signature" and _is_optional_boolean_prop(parsed, child)
        )
        if count < BOOL_PROPS_WARNING_THRESHOLD:
            continue
        severity = Severity.ERROR if count >= BOOL_PROPS_ERROR_THRESHOLD else Severity.WARNING
        msg = f"'{name}' declares {count} optional boolean props; {BOOL_PROPS_FIX}"
        yield Finding(parsed.path, line_of(decl), CHECK_ID, severity, msg)


def check_component_complexity(parsed: ParsedFile) -> list[Finding]:
    if not jn.is_eligible(parsed, jn.SCRIPT_LANGUAGES_SET, skip_tests=True):
        return []
    text = parsed.text
    findings: list[Finding] = []
    if text.count("useState") >= STATE_WARNING_THRESHOLD:
        findings.extend(_state_soup_findings(parsed))
    if "<" in text and text.count("?") >= MIN_NESTED_TERNARIES and jn.has_jsx(parsed):
        findings.extend(_nested_jsx_ternary_findings(parsed))
    if parsed.language in jn.TS_LANGUAGES and "Props" in text and "boolean" in text:
        findings.extend(_boolean_props_findings(parsed))
    return sorted(findings, key=lambda finding: finding.line) if len(findings) > 1 else findings


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="React Component State Soup, Nested JSX Ternaries, and Boolean Prop Explosion",
    summary=(
        "PascalCase React components or custom use* hooks with 5+ (warning) or 7+ (error) direct useState / "
        "React.useState calls, nested ternary expressions whose branches contain JSX, and *Props interfaces or "
        "object type aliases with 4+ (warning) or 6+ (error) optional boolean props in JS/TS/JSX/TSX. "
        "Tests and .d.ts are exempt."
    ),
    run=check_component_complexity,
)
