from collections.abc import Iterator
from pathlib import PurePath

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.files.path_roles import is_test_path
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.calls import callee_of
from pristine.syntax.nodes import FUNCTION_KINDS
from pristine.syntax.parsing import ParsedFile, line_of, node_text, owned_nodes

CHECK_ID = "TEST-8"
REQUIRED_TEXT = dict.fromkeys(SCRIPT_LANGUAGES, ("@testing-library/",))
DOM_QUERY_METHODS = frozenset({"querySelector", "querySelectorAll", "getElementsByClassName"})
CONTAINER_PROPERTIES = frozenset({"firstChild", "children"})
USER_EVENT_METHODS = frozenset(
    {"click", "dblClick", "tripleClick", "type", "clear", "selectOptions", "deselectOptions", "upload"}
) | {"hover", "unhover", "keyboard", "pointer", "tab", "paste", "copy", "cut"}
SNAPSHOT_MATCHERS = frozenset({"toMatchSnapshot", "toMatchInlineSnapshot"})
WHOLE_DOM_NAMES = frozenset({"container", "baseElement"})
CALLBACK_KINDS = frozenset({"arrow_function", "function_expression"})
EXPECT_CALLEES = frozenset({"expect", "expect.soft"})
DOM_QUERY_MESSAGE = "query by accessible role/label (getByRole, getByLabelText) instead of fragile DOM selectors"
WAITFOR_EVENT_MESSAGE = "do not fire user/DOM events inside waitFor(); waitFor retries and re-triggers side effects"
SNAPSHOT_MESSAGE = "avoid whole-DOM snapshots that couple tests to markup and Tailwind classes; assert visible behavior"


def _unwrap(node: Node | None) -> Node | None:
    while node is not None and node.type in {"parenthesized_expression", "await_expression"}:
        node = node.named_children[0] if node.named_children else None
    return node


def _is_container_ref(node: Node | None) -> bool:
    expr = _unwrap(node)
    if expr is None:
        return False
    if expr.type == "identifier":
        return node_text(expr) == "container"
    return expr.type == "member_expression" and node_text(expr.child_by_field_name("property")) == "container"


def _is_dom_query_call(call: Node) -> bool:
    fn = call.child_by_field_name("function")
    return (
        fn is not None
        and fn.type == "member_expression"
        and node_text(fn.child_by_field_name("property")) in DOM_QUERY_METHODS
    )


def _dom_query_findings(parsed: ParsedFile) -> Iterator[Finding]:
    for call in parsed.nodes_of("call_expression"):
        if _is_dom_query_call(call):
            yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.WARNING, DOM_QUERY_MESSAGE)
    for member in parsed.nodes_of("member_expression"):
        prop = node_text(member.child_by_field_name("property"))
        if prop in CONTAINER_PROPERTIES and _is_container_ref(member.child_by_field_name("object")):
            yield Finding(parsed.path, line_of(member), CHECK_ID, Severity.WARNING, DOM_QUERY_MESSAGE)


def _is_user_setup_call(node: Node | None) -> bool:
    expr = _unwrap(node)
    return expr is not None and expr.type == "call_expression" and callee_of(expr) == "userEvent.setup"


def _user_event_bindings(parsed: ParsedFile) -> frozenset[str]:
    names: set[str] = set()
    for node in parsed.nodes_of("variable_declarator", "assignment_expression"):
        target = node.child_by_field_name("name" if node.type == "variable_declarator" else "left")
        value = node.child_by_field_name("value" if node.type == "variable_declarator" else "right")
        name = node_text(target) if target is not None and target.type == "identifier" else None
        if name is not None and _is_user_setup_call(value):
            names.add(name)
    return frozenset(names)


def _is_event_side_effect(call: Node, user_vars: frozenset[str]) -> bool:
    callee = callee_of(call)
    if callee == "fireEvent" or callee.startswith(("fireEvent.", "userEvent.")):
        return True
    fn = call.child_by_field_name("function")
    if fn is None or fn.type != "member_expression":
        return False
    obj = _unwrap(fn.child_by_field_name("object"))
    prop = node_text(fn.child_by_field_name("property"))
    return (
        obj is not None
        and obj.type == "identifier"
        and (node_text(obj) or "") in user_vars
        and prop in USER_EVENT_METHODS
    )


def _waitfor_callback(call: Node) -> Node | None:
    callee = callee_of(call)
    if callee != "waitFor" and not callee.endswith(".waitFor"):
        return None
    arguments = call.child_by_field_name("arguments")
    if arguments is None or not arguments.named_children:
        return None
    first = _unwrap(arguments.named_children[0])
    return first if first is not None and first.type in CALLBACK_KINDS else None


def _callback_event_findings(
    parsed: ParsedFile, callback: Node, user_vars: frozenset[str], seen: set[int]
) -> Iterator[Finding]:
    body = callback.child_by_field_name("body")
    if body is None or body.type in FUNCTION_KINDS:
        return
    for inner in (body, *owned_nodes(body, FUNCTION_KINDS)):
        if inner.type == "call_expression" and inner.start_byte not in seen and _is_event_side_effect(inner, user_vars):
            seen.add(inner.start_byte)
            yield Finding(parsed.path, line_of(inner), CHECK_ID, Severity.ERROR, WAITFOR_EVENT_MESSAGE)


def _waitfor_side_effect_findings(parsed: ParsedFile) -> Iterator[Finding]:
    user_vars = _user_event_bindings(parsed)
    seen: set[int] = set()
    for call in parsed.nodes_of("call_expression"):
        callback = _waitfor_callback(call)
        if callback is not None:
            yield from _callback_event_findings(parsed, callback, user_vars, seen)


def _is_whole_dom_target(node: Node | None) -> bool:
    expr = _unwrap(node)
    if expr is None:
        return False
    if expr.type == "identifier":
        return node_text(expr) in WHOLE_DOM_NAMES
    if expr.type == "member_expression":
        return node_text(expr.child_by_field_name("property")) in WHOLE_DOM_NAMES
    if expr.type == "call_expression":
        callee = callee_of(expr)
        return callee == "asFragment" or callee.endswith(".asFragment")
    return False


def _is_whole_dom_snapshot(call: Node) -> bool:
    fn = call.child_by_field_name("function")
    if fn is None or fn.type != "member_expression":
        return False
    if node_text(fn.child_by_field_name("property")) not in SNAPSHOT_MATCHERS:
        return False
    expect_call = _unwrap(fn.child_by_field_name("object"))
    if expect_call is None or expect_call.type != "call_expression" or callee_of(expect_call) not in EXPECT_CALLEES:
        return False
    arguments = expect_call.child_by_field_name("arguments")
    return (
        arguments is not None and bool(arguments.named_children) and _is_whole_dom_target(arguments.named_children[0])
    )


def _snapshot_findings(parsed: ParsedFile) -> Iterator[Finding]:
    for call in parsed.nodes_of("call_expression"):
        if _is_whole_dom_snapshot(call):
            yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.WARNING, SNAPSHOT_MESSAGE)


def check_rtl_craft(parsed: ParsedFile) -> list[Finding]:
    if parsed.language not in SCRIPT_LANGUAGES or not is_test_path(PurePath(parsed.path)):
        return []
    findings = [
        *_dom_query_findings(parsed),
        *_waitfor_side_effect_findings(parsed),
        *_snapshot_findings(parsed),
    ]
    return sorted(findings, key=lambda finding: finding.line)


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="React Testing Library Craft",
    summary=(
        "React Testing Library anti-patterns in JS/TS/JSX/TSX test files importing @testing-library/: "
        "fragile DOM selector/child queries, user/DOM events fired inside waitFor() callbacks, and "
        "whole-DOM snapshots on container, baseElement, or asFragment()."
    ),
    run=requiring(mentions_any(REQUIRED_TEXT), check_rtl_craft),
)
