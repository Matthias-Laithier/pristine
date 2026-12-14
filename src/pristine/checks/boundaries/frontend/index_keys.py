from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.frontend import jsx_nodes as jn
from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding, Severity
from pristine.syntax.nodes import FUNCTION_KINDS
from pristine.syntax.parsing import ParsedFile, line_of

CHECK_ID = "SAFE-21"
MIN_MAP_PARAMS = 2
KEY_FIX = "use a stable unique identifier from the item instead of the array index"
RANDOM_KEY_CALLEES = frozenset(
    {"Math.random", "crypto.randomUUID", "randomUUID", "uuid", "uuidv4", "uuidv1", "nanoid", "Date.now"}
)
RANDOM_KEY_MSG = (
    "uses unstable random/timestamp React key '{}()'; this destroys and remounts the component on every render — "
    "use a stable unique item id"
)


def _parameter_name(parsed: ParsedFile, parameter: Node) -> str | None:
    if parameter.type == "identifier":
        return parsed.text_of(parameter)
    if parameter.type == "assignment_pattern":
        left = parameter.child_by_field_name("left")
        return parsed.text_of(left) if left is not None and left.type == "identifier" else None
    if parameter.type in {"required_parameter", "optional_parameter"}:
        pattern = parameter.child_by_field_name("pattern")
        return parsed.text_of(pattern) if pattern is not None and pattern.type == "identifier" else None
    return None


def _second_param_name(parsed: ParsedFile, callback: Node) -> str | None:
    params = callback.child_by_field_name("parameters")
    if params is None or params.named_child_count < MIN_MAP_PARAMS:
        return None
    return _parameter_name(parsed, params.named_child(1))


def _map_callback(parsed: ParsedFile, call: Node) -> Node | None:
    fn = call.child_by_field_name("function")
    if fn is None or fn.type != "member_expression" or parsed.text_of(fn.child_by_field_name("property")) != "map":
        return None
    args = call.child_by_field_name("arguments")
    first = args.named_child(0) if args is not None and args.named_child_count else None
    return first if first is not None and first.type in {"arrow_function", "function_expression"} else None


def _expr_uses_index_only(parsed: ParsedFile, inner: Node, index_name: str) -> bool:
    if inner.type == "identifier":
        return parsed.text_of(inner) == index_name
    if inner.type == "template_string":
        subs = [c for c in inner.named_children if c.type == "template_substitution"]
        return bool(subs) and all(
            s.named_child_count == 1
            and s.named_child(0).type == "identifier"
            and parsed.text_of(s.named_child(0)) == index_name
            for s in subs
        )
    if inner.type == "call_expression" and parsed.text_of(inner.child_by_field_name("function")) == "String":
        args = inner.child_by_field_name("arguments")
        return (
            args is not None
            and args.named_child_count == 1
            and args.named_child(0).type == "identifier"
            and parsed.text_of(args.named_child(0)) == index_name
        )
    return False


def _index_key_value(parsed: ParsedFile, value: Node | None, index_name: str) -> bool:
    if value is None or value.type != "jsx_expression" or value.named_child_count != 1:
        return False
    return _expr_uses_index_only(parsed, value.named_child(0), index_name)


def _random_key_findings(parsed: ParsedFile) -> Iterator[Finding]:
    if not any(tok in parsed.text for tok in ("random", "uuid", "nanoid", "Date.now")):
        return
    for element in jn.jsx_openings(parsed):
        val = jn.jsx_attr(element, "key", parsed)
        if val is None or val.type != "jsx_expression" or val.named_child_count != 1:
            continue
        inner = val.named_child(0)
        if inner.type != "call_expression":
            continue
        callee = jn.callee_text(parsed, inner)
        if callee in RANDOM_KEY_CALLEES:
            yield Finding(parsed.path, line_of(element), CHECK_ID, Severity.ERROR, RANDOM_KEY_MSG.format(callee))


def _callback_jsx_elements(callback: Node) -> Iterator[Node]:
    body = callback.child_by_field_name("body")
    if body is None:
        return
    pending = [body]
    while pending:
        current = pending.pop()
        if current.type in jn.JSX_OPENING_KINDS:
            yield current
        if current != body and current.type in FUNCTION_KINDS:
            continue
        if current.named_child_count:
            pending.extend(reversed(current.named_children))


def _callback_findings(parsed: ParsedFile, callback: Node, index_name: str) -> Iterator[Finding]:
    for element in _callback_jsx_elements(callback):
        if _index_key_value(parsed, jn.jsx_attr(element, "key", parsed), index_name):
            msg = f"uses array index '{index_name}' as React key; {KEY_FIX}"
            yield Finding(parsed.path, line_of(element), CHECK_ID, Severity.ERROR, msg)


def _index_key_findings(parsed: ParsedFile) -> Iterator[Finding]:
    for call in parsed.nodes_of("call_expression"):
        callback = _map_callback(parsed, call)
        index_name = None if callback is None else _second_param_name(parsed, callback)
        if callback is not None and index_name is not None:
            yield from _callback_findings(parsed, callback, index_name)


def check_index_keys(parsed: ParsedFile) -> list[Finding]:
    text = parsed.text
    if not jn.is_eligible(parsed, jn.JSX_LANGUAGES) or "key" not in text or "<" not in text or not jn.has_jsx(parsed):
        return []
    findings = [
        *(_index_key_findings(parsed) if ".map" in text else ()),
        *_random_key_findings(parsed),
    ]
    return sorted(findings, key=lambda f: f.line) if len(findings) > 1 else findings


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Array Index as React Key",
    summary="Passing the second .map() callback parameter (array index) directly as a JSX key prop in TSX/JSX.",
    run=check_index_keys,
)
