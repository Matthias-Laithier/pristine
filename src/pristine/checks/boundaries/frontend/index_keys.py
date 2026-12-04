from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.frontend.jsx_nodes import JSX_OPENING_KINDS, jsx_attributes
from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.reports.findings import Finding, Severity
from pristine.syntax.nodes import FUNCTION_KINDS
from pristine.syntax.parsing import ParsedFile, line_of, node_text

CHECK_ID = "SAFE-21"
JSX_LANGUAGES = ("tsx", "javascript")
MIN_MAP_PARAMS = 2
REQUIRED_TEXT = dict.fromkeys(JSX_LANGUAGES, ("key",))
KEY_FIX = "use a stable unique identifier from the item instead of the array index"


def _parameter_name(parameter: Node) -> str | None:
    if parameter.type == "identifier":
        return node_text(parameter)
    if parameter.type == "assignment_pattern":
        left = parameter.child_by_field_name("left")
        return node_text(left) if left is not None and left.type == "identifier" else None
    if parameter.type in {"required_parameter", "optional_parameter"}:
        pattern = parameter.child_by_field_name("pattern")
        return node_text(pattern) if pattern is not None and pattern.type == "identifier" else None
    return None


def _second_param_name(callback: Node) -> str | None:
    params = callback.child_by_field_name("parameters")
    if params is None or len(params.named_children) < MIN_MAP_PARAMS:
        return None
    return _parameter_name(params.named_children[1])


def _map_callback(call: Node) -> Node | None:
    fn = call.child_by_field_name("function")
    if fn is None or fn.type != "member_expression" or node_text(fn.child_by_field_name("property")) != "map":
        return None
    args = call.child_by_field_name("arguments")
    if args is None or not args.named_children:
        return None
    first = args.named_children[0]
    return first if first.type in {"arrow_function", "function_expression"} else None


def _index_key_value(value: Node | None, index_name: str) -> bool:
    if value is None or value.type != "jsx_expression" or len(value.named_children) != 1:
        return False
    inner = value.named_children[0]
    return inner.type == "identifier" and node_text(inner) == index_name


def _callback_jsx_elements(callback: Node) -> Iterator[Node]:
    body = callback.child_by_field_name("body")
    if body is None:
        return
    pending = [body]
    while pending:
        current = pending.pop()
        if current.type in JSX_OPENING_KINDS:
            yield current
        if current != body and current.type in FUNCTION_KINDS:
            continue
        pending.extend(reversed(current.named_children))


def _callback_findings(parsed: ParsedFile, callback: Node, index_name: str) -> Iterator[Finding]:
    for element in _callback_jsx_elements(callback):
        if _index_key_value(jsx_attributes(element).get("key"), index_name):
            message = f"uses array index '{index_name}' as React key; {KEY_FIX}"
            yield Finding(parsed.path, line_of(element), CHECK_ID, Severity.ERROR, message)


def _index_key_findings(parsed: ParsedFile) -> Iterator[Finding]:
    for call in parsed.nodes_of("call_expression"):
        callback = _map_callback(call)
        index_name = None if callback is None else _second_param_name(callback)
        if callback is not None and index_name is not None:
            yield from _callback_findings(parsed, callback, index_name)


def check_index_keys(parsed: ParsedFile) -> list[Finding]:
    if parsed.language not in JSX_LANGUAGES or ".map" not in parsed.text or not parsed.nodes_of(*JSX_OPENING_KINDS):
        return []
    return list(_index_key_findings(parsed))


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Array Index as React Key",
    summary="Passing the second .map() callback parameter (array index) directly as a JSX key prop in TSX/JSX.",
    run=requiring(mentions_any(REQUIRED_TEXT), check_index_keys),
)
