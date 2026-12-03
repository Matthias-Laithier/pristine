from collections.abc import Iterator
from pathlib import PurePath

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.files.path_roles import is_test_path
from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of, node_text
from pristine.syntax.python_calls import import_bindings, keyword_values, positional_arguments, qualified_callee

CHECK_ID = "SAFE-33"
TYPE_ADAPTER = "pydantic.TypeAdapter"
JSON_DUMPS = frozenset({"json.dumps", "orjson.dumps"})
JSON_LOADS = frozenset({"json.loads", "orjson.loads"})
BASE_SETTINGS = frozenset({"pydantic_settings.BaseSettings", "pydantic.BaseSettings"})
SECRET_WORDS = frozenset(
    {
        "password",
        "passwd",
        "secret",
        "api_key",
        "access_token",
        "refresh_token",
        "auth_token",
        "private_key",
        "client_secret",
        "signing_secret",
        "webhook_secret",
    }
)
PLAIN_STR_ANNOTATIONS = frozenset({"str", "str|None", "None|str"})
OPTIONAL_STR_SUFFIXES = ("Optional[str]", "Union[str,None]", "Union[None,str]")
OPTIONAL_STR_PREFIXES = frozenset({"Optional", "typing.Optional", "Union", "typing.Union"})
REQUIRED_TEXT = {"python": ("TypeAdapter", "model_dump", "model_validate", "BaseSettings")}
TYPE_ADAPTER_MSG = (
    "constructing TypeAdapter inside a function recompiles its Rust schema on every call; hoist it to module scope"
)
DUMP_JSON_MSG = "use '.model_dump_json()' instead of dumping to a dict and re-encoding JSON"
VALIDATE_JSON_MSG = "use '.model_validate_json()' directly instead of 'json.loads()' + 'model_validate()'"


def _param_name(param: Node) -> str | None:
    if param.type == "identifier":
        return node_text(param)
    named = param.child_by_field_name("name")
    if named is not None:
        return node_text(named)
    first = param.named_children[0] if param.named_children else None
    return None if first is None else _param_name(first)


def _function_param_names(function: Node) -> set[str]:
    param_list = function.child_by_field_name("parameters")
    return {
        name
        for child in ([] if param_list is None else param_list.named_children)
        if (name := _param_name(child)) is not None
    }


def _enclosing_function_params(node: Node) -> tuple[bool, set[str]]:
    in_function = False
    params: set[str] = set()
    parent = node.parent
    while parent is not None:
        if parent.type == "function_definition":
            in_function = True
            params.update(_function_param_names(parent))
        parent = parent.parent
    return in_function, params


def _first_argument(call: Node, keyword: str) -> Node | None:
    arguments = call.child_by_field_name("arguments")
    if arguments is None:
        return None
    positional = positional_arguments(arguments.named_children)
    return positional[0] if positional else keyword_values(arguments.named_children).get(keyword)


def _has_method(callee: str, method: str) -> bool:
    return "." in callee and callee.rsplit(".", 1)[-1] == method


def _is_secret_field(name: str) -> bool:
    lowered = name.lower()
    return lowered in SECRET_WORDS or any(lowered.endswith(f"_{word}") for word in SECRET_WORDS)


def _is_plain_str_type(type_node: Node | None) -> bool:
    if type_node is None:
        return False
    compact = "".join((node_text(type_node) or "").split()).strip("()")
    if compact in PLAIN_STR_ANNOTATIONS:
        return True
    if not compact.endswith(OPTIONAL_STR_SUFFIXES):
        return False
    prefix = compact[: compact.rfind("[")]
    return prefix in OPTIONAL_STR_PREFIXES or prefix.endswith((".Optional", ".Union"))


def _inherits_base_settings(definition: Node, bindings: dict[str, str]) -> bool:
    bases = definition.child_by_field_name("superclasses")
    if bases is None:
        return False
    return any(
        (qualified_callee(node_text(base) or "", bindings) or "") in BASE_SETTINGS for base in bases.named_children
    )


def _assignment_of(statement: Node) -> Node | None:
    if statement.type == "assignment":
        return statement
    first = (
        statement.named_children[0] if statement.type == "expression_statement" and statement.named_children else None
    )
    return first if first is not None and first.type == "assignment" else None


def _type_adapter_finding(parsed: ParsedFile, call: Node, qualified: str | None) -> Finding | None:
    if qualified != TYPE_ADAPTER:
        return None
    in_function, params = _enclosing_function_params(call)
    if not in_function:
        return None
    first = _first_argument(call, "type")
    if first is not None and first.type == "identifier" and node_text(first) in params:
        return None
    return Finding(parsed.path, line_of(call), CHECK_ID, Severity.WARNING, TYPE_ADAPTER_MSG)


def _double_serde_finding(
    parsed: ParsedFile, call: Node, callee: str, qualified: str | None, bindings: dict[str, str]
) -> Finding | None:
    if qualified in JSON_DUMPS:
        inner = _first_argument(call, "obj")
        if inner is not None and inner.type == "call" and _has_method(callee_of(inner), "model_dump"):
            return Finding(parsed.path, line_of(call), CHECK_ID, Severity.WARNING, DUMP_JSON_MSG)
    if _has_method(callee, "model_validate"):
        inner = _first_argument(call, "obj")
        inner_qualified = (
            qualified_callee(callee_of(inner), bindings) if inner is not None and inner.type == "call" else None
        )
        if inner_qualified in JSON_LOADS:
            return Finding(parsed.path, line_of(call), CHECK_ID, Severity.WARNING, VALIDATE_JSON_MSG)
    return None


def _call_findings(parsed: ParsedFile, bindings: dict[str, str]) -> Iterator[Finding]:
    for call in parsed.nodes_of("call"):
        callee = callee_of(call)
        qualified = qualified_callee(callee, bindings)
        if (adapter_finding := _type_adapter_finding(parsed, call, qualified)) is not None:
            yield adapter_finding
        if (serde_finding := _double_serde_finding(parsed, call, callee, qualified, bindings)) is not None:
            yield serde_finding


def _secret_field_finding(parsed: ParsedFile, statement: Node) -> Finding | None:
    assignment = _assignment_of(statement)
    left = None if assignment is None else assignment.child_by_field_name("left")
    name = node_text(left) if left is not None and left.type == "identifier" else None
    annotation = None if assignment is None else assignment.child_by_field_name("type")
    if name is None or not _is_secret_field(name) or not _is_plain_str_type(annotation):
        return None
    message = f"secret field '{name}' on BaseSettings should use 'pydantic.SecretStr' instead of plain 'str'"
    return Finding(parsed.path, line_of(statement), CHECK_ID, Severity.ERROR, message)


def _settings_secret_findings(parsed: ParsedFile, bindings: dict[str, str]) -> Iterator[Finding]:
    for definition in parsed.nodes_of("class_definition"):
        if not _inherits_base_settings(definition, bindings):
            continue
        body = definition.child_by_field_name("body")
        findings = (_secret_field_finding(parsed, stmt) for stmt in ([] if body is None else body.named_children))
        yield from (finding for finding in findings if finding is not None)


def check_pydantic_perf(parsed: ParsedFile) -> list[Finding]:
    if parsed.language != "python" or is_test_path(PurePath(parsed.path)):
        return []
    bindings = import_bindings(parsed)
    findings = [*_call_findings(parsed, bindings), *_settings_secret_findings(parsed, bindings)]
    return sorted(findings, key=lambda finding: finding.line)


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Pydantic v2 Hot-Path Performance and SecretStr",
    summary=(
        "Function-scoped pydantic.TypeAdapter construction (exempt when given a function parameter), "
        "json/orjson double-serde round-trips with model_dump/model_validate, and plain str secret fields on BaseSettings. "
        "Tests are exempt."
    ),
    run=requiring(mentions_any(REQUIRED_TEXT), check_pydantic_perf),
)
