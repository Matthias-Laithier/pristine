from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import requiring
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.calls import callee_of
from pristine.syntax.nodes import FUNCTION_KINDS
from pristine.syntax.parsing import ParsedFile, line_of, node_text, owned_nodes

CHECK_ID = "TEST-8"
DOM_QUERY_METHODS = frozenset({"querySelector", "querySelectorAll", "getElementsByClassName"})
CONTAINER_PROPERTIES = frozenset({"firstChild", "children"})
USER_EVENT_METHODS = frozenset(
    {"click", "dblClick", "tripleClick", "type", "clear", "selectOptions", "deselectOptions", "upload"}
) | {"hover", "unhover", "keyboard", "pointer", "tab", "paste", "copy", "cut"}
SNAPSHOT_MATCHERS = frozenset({"toMatchSnapshot", "toMatchInlineSnapshot"})
WHOLE_DOM_NAMES = frozenset({"container", "baseElement"})
CALLBACK_KINDS = frozenset({"arrow_function", "function_expression"})
EXPECT_CALLEES = frozenset({"expect", "expect.soft"})
RTL_MARKERS = ("fireEvent", "userEvent", "waitFor(", "screen.")
DOM_QUERY_MESSAGE = "query by accessible role/label (getByRole, getByLabelText) instead of fragile DOM selectors"
WAITFOR_EVENT_MESSAGE = "do not fire user/DOM events inside waitFor(); waitFor retries and re-triggers side effects"
SNAPSHOT_MESSAGE = "avoid whole-DOM snapshots that couple tests to markup and Tailwind classes; assert visible behavior"


def _unwrap(node: Node | None) -> Node | None:
    while node is not None and node.type in {"parenthesized_expression", "await_expression"}:
        node = node.named_children[0] if node.named_child_count else None
    return node


def _is_container_ref(node: Node | None, parsed: ParsedFile) -> bool:
    expr = _unwrap(node)
    if expr is None:
        return False
    if expr.type == "identifier":
        return parsed.text_of(expr) == "container"
    return expr.type == "member_expression" and parsed.text_of(expr.child_by_field_name("property")) == "container"


def _dom_call_findings(parsed: ParsedFile) -> Iterator[Finding]:
    if "querySelector" not in parsed.text and "getElementsByClassName" not in parsed.text:
        return
    for call in parsed.nodes_of("call_expression"):
        fn = call.child_by_field_name("function")
        if (
            fn is not None
            and fn.type == "member_expression"
            and parsed.text_of(fn.child_by_field_name("property")) in DOM_QUERY_METHODS
        ):
            yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.WARNING, DOM_QUERY_MESSAGE)


def _container_prop_findings(parsed: ParsedFile) -> Iterator[Finding]:
    if "container" not in parsed.text or ("firstChild" not in parsed.text and "children" not in parsed.text):
        return
    for member in parsed.nodes_of("member_expression"):
        if parsed.text_of(member.child_by_field_name("property")) in CONTAINER_PROPERTIES and _is_container_ref(
            member.child_by_field_name("object"), parsed
        ):
            yield Finding(parsed.path, line_of(member), CHECK_ID, Severity.WARNING, DOM_QUERY_MESSAGE)


def _user_event_bindings(parsed: ParsedFile) -> frozenset[str]:
    if "userEvent" not in parsed.text or "setup" not in parsed.text:
        return frozenset[str]()
    names: set[str] = set()
    for node in parsed.nodes_of("variable_declarator", "assignment_expression"):
        is_decl = node.type == "variable_declarator"
        target = node.child_by_field_name("name" if is_decl else "left")
        value = _unwrap(node.child_by_field_name("value" if is_decl else "right"))
        if (
            target is not None
            and target.type == "identifier"
            and value is not None
            and value.type == "call_expression"
            and callee_of(value) == "userEvent.setup"
            and (name := parsed.text_of(target)) is not None
        ):
            names.add(name)
    return frozenset(names)


def _is_event_side_effect(call: Node, user_vars: frozenset[str]) -> bool:
    callee = callee_of(call)
    if callee == "fireEvent" or callee.startswith(("fireEvent.", "userEvent.")):
        return True
    if not user_vars:
        return False
    fn = call.child_by_field_name("function")
    if fn is None or fn.type != "member_expression":
        return False
    obj = _unwrap(fn.child_by_field_name("object"))
    return (
        obj is not None
        and obj.type == "identifier"
        and (node_text(obj) or "") in user_vars
        and node_text(fn.child_by_field_name("property")) in USER_EVENT_METHODS
    )


def _waitfor_body(call: Node) -> Node | None:
    callee = callee_of(call)
    if callee != "waitFor" and not callee.endswith(".waitFor"):
        return None
    arguments = call.child_by_field_name("arguments")
    first = _unwrap(arguments.named_children[0]) if arguments is not None and arguments.named_child_count else None
    body = first.child_by_field_name("body") if first is not None and first.type in CALLBACK_KINDS else None
    return None if body is None or body.type in FUNCTION_KINDS else body


def _callback_events(parsed: ParsedFile, body: Node, user_vars: frozenset[str], seen: set[int]) -> Iterator[Finding]:
    for inner in (body, *owned_nodes(body, FUNCTION_KINDS)):
        if inner.type == "call_expression" and inner.start_byte not in seen and _is_event_side_effect(inner, user_vars):
            seen.add(inner.start_byte)
            yield Finding(parsed.path, line_of(inner), CHECK_ID, Severity.ERROR, WAITFOR_EVENT_MESSAGE)


def _waitfor_side_effect_findings(parsed: ParsedFile) -> Iterator[Finding]:
    text = parsed.text
    if "waitFor" not in text or ("fireEvent" not in text and "userEvent" not in text):
        return
    user_vars: frozenset[str] | None = None
    seen: set[int] = set()
    for call in parsed.nodes_of("call_expression"):
        if (body := _waitfor_body(call)) is None:
            continue
        user_vars = _user_event_bindings(parsed) if user_vars is None else user_vars
        yield from _callback_events(parsed, body, user_vars, seen)


def _is_whole_dom_target(node: Node | None, parsed: ParsedFile) -> bool:
    expr = _unwrap(node)
    if expr is None:
        return False
    if expr.type == "identifier":
        return parsed.text_of(expr) in WHOLE_DOM_NAMES
    if expr.type == "member_expression":
        return parsed.text_of(expr.child_by_field_name("property")) in WHOLE_DOM_NAMES
    if expr.type == "call_expression":
        callee = callee_of(expr)
        return callee == "asFragment" or callee.endswith(".asFragment")
    return False


def _snapshot_findings(parsed: ParsedFile) -> Iterator[Finding]:
    if "toMatchSnapshot" not in parsed.text and "toMatchInlineSnapshot" not in parsed.text:
        return
    for call in parsed.nodes_of("call_expression"):
        fn = call.child_by_field_name("function")
        if (
            fn is None
            or fn.type != "member_expression"
            or parsed.text_of(fn.child_by_field_name("property")) not in SNAPSHOT_MATCHERS
        ):
            continue
        expect_call = _unwrap(fn.child_by_field_name("object"))
        if expect_call is None or expect_call.type != "call_expression" or callee_of(expect_call) not in EXPECT_CALLEES:
            continue
        args = expect_call.child_by_field_name("arguments")
        if args is not None and args.named_child_count and _is_whole_dom_target(args.named_children[0], parsed):
            yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.WARNING, SNAPSHOT_MESSAGE)


def check_rtl_craft(parsed: ParsedFile) -> list[Finding]:
    findings = [
        *_dom_call_findings(parsed),
        *_container_prop_findings(parsed),
        *_waitfor_side_effect_findings(parsed),
        *_snapshot_findings(parsed),
    ]
    return sorted(findings, key=lambda finding: finding.line)


def _needs_check(parsed: ParsedFile) -> bool:
    has_rtl = "@testing-library/" in parsed.text or (
        parsed.language == "tsx" and any(m in parsed.text for m in RTL_MARKERS)
    )
    return parsed.is_test and parsed.language in SCRIPT_LANGUAGES and has_rtl


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="React Testing Library Craft",
    summary=(
        "React Testing Library anti-patterns in JS/TS/JSX/TSX test files importing @testing-library/: "
        "fragile DOM selector/child queries, user/DOM events fired inside waitFor() callbacks, and "
        "whole-DOM snapshots on container, baseElement, or asFragment()."
    ),
    run=requiring(_needs_check, check_rtl_craft),
)
