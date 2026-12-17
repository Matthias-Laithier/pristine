import json

lazy from tree_sitter import Node

from pristine.checks.core.readability.agent_integrity.encoded_data.static_strings import Scopes, static_string
from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import calls_of
from pristine.syntax.parsing import ParsedFile, line_of, node_text
from pristine.syntax.python_calls import import_bindings, qualified_callee

CHECK_ID = "STR-31"
MIN_RECORDS = 5
MIN_ENTRIES = 10
MIN_LENGTH = 100
DECODERS = frozenset({"json.loads", "orjson.loads", "ujson.loads", "simplejson.loads"})


def _structured_json(value: str | None) -> bool:
    if value is None or not value.lstrip().startswith(("[", "{")):
        return False
    try:
        return isinstance(json.loads(value), (list, dict))
    except ValueError, RecursionError:
        return False


def _packed_records(call: Node, separator: str | None, scopes: Scopes) -> bool:
    if separator is None or separator not in {"|", ";", "\n", "\t", ","}:
        return False
    method = call.child_by_field_name("function")
    receiver = method.child_by_field_name("object") if method is not None else None
    value = static_string(receiver, scopes)
    if value is None:
        return False
    rows = [row for row in value.split(separator) if row.strip()]
    if len(rows) < MIN_RECORDS:
        return False
    if separator == "|" and len(value) >= MIN_LENGTH and len(rows) >= MIN_ENTRIES:
        return True
    fields = {":", "=", ",", "\t"} - {separator}
    return any(all(field in row for row in rows) for field in fields)


def _input(args: list[Node]) -> Node | None:
    for arg in args:
        if arg.type == "comment":
            continue
        if arg.type != "keyword_argument":
            return arg
        if node_text(arg.child_by_field_name("name")) in {"s", "json_data", "data", "sep"}:
            return arg.child_by_field_name("value")
    return None


def check_encoded_data(parsed: ParsedFile) -> list[Finding]:
    if parsed.is_test or not any(token in parsed.text for token in ("loads", "validate_json", "split")):
        return []
    scopes: Scopes = {}
    bindings = import_bindings(parsed)
    findings: list[Finding] = []
    for call, name, args in calls_of(parsed, "call"):
        target = qualified_callee(name, bindings) or name
        decoder = target in DECODERS or name.endswith((".model_validate_json", ".validate_json"))
        if name.endswith(".split") and _packed_records(call, static_string(_input(args), scopes), scopes):
            message = "replace the delimiter-packed string with a structured collection"
        elif decoder and _structured_json(static_string(_input(args), scopes)):
            message = "use a typed constructor or collection literal instead of decoding source-defined JSON"
        else:
            continue
        findings.append(Finding(parsed.path, line_of(call), CHECK_ID, Severity.ERROR, message))
    return findings


CHECK = FileCheck(
    CHECK_ID,
    "Encoded Python Data Structures",
    "Outside tests, static JSON objects/arrays passed to json, orjson, ujson or simplejson loads, model_validate_json "
    "or validate_json. Follows single-assignment module and local names, aliases, literal + and strip(). "
    "Also split on 10+ pipe-separated entries (100+ characters) or 5+ records with repeated fields "
    "separated by pipes, semicolons, commas, tabs or newlines.",
    check_encoded_data,
)
