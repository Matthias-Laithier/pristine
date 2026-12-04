from collections.abc import Iterator
from pathlib import PurePath

lazy from tree_sitter import Node

from pristine.checks.boundaries.backend.pydantic_perf.settings_secrets import settings_secret_findings
from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.files.path_roles import is_test_path
from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of, node_text, subtree_nodes
from pristine.syntax.python_calls import import_bindings, keyword_values, positional_arguments, qualified_callee

CHECK_ID = "SAFE-33"
TYPE_ADAPTER = "pydantic.TypeAdapter"
JSON_DUMPS = frozenset({"json.dumps"})
JSON_LOADS = frozenset({"json.loads", "orjson.loads"})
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


def _is_zero_maxsize(expr: Node) -> bool:
    if expr.type != "call":
        return False
    args = expr.child_by_field_name("arguments")
    children = [] if args is None else [c for c in args.named_children if c.type != "comment"]
    maxsize = keyword_values(children).get("maxsize")
    if maxsize is None:
        pos = positional_arguments(children)
        maxsize = pos[0] if pos else None
    return maxsize is not None and (node_text(maxsize) or "").strip("() ") in {"0", "False"}


def _is_cached_zero_arg(function: Node, bindings: dict[str, str]) -> bool:
    parent = function.parent
    if _function_param_names(function) or parent is None or parent.type != "decorated_definition":
        return False
    for child in parent.named_children:
        if child.type != "decorator" or not child.named_children:
            continue
        expr = child.named_children[0]
        raw = callee_of(expr) if expr.type == "call" else (node_text(expr) or "")
        q = qualified_callee(raw, bindings)
        if q == "functools.cache" or (q == "functools.lru_cache" and not _is_zero_maxsize(expr)):
            return True
    return False


def _enclosing_function_info(node: Node) -> tuple[Node | None, set[str]]:
    immediate: Node | None = None
    params: set[str] = set()
    child, parent = node, node.parent
    while parent is not None:
        if parent.type == "function_definition" and child != parent.child_by_field_name("parameters"):
            immediate = immediate or parent
            params.update(_function_param_names(parent))
        child, parent = parent, parent.parent
    return immediate, params


def _first_argument(call: Node, keyword: str) -> Node | None:
    arguments = call.child_by_field_name("arguments")
    if arguments is None:
        return None
    children = [c for c in arguments.named_children if c.type != "comment"]
    positional = positional_arguments(children)
    return positional[0] if positional else keyword_values(children).get(keyword)


def _has_extra_dump_args(call: Node) -> bool:
    arguments = call.child_by_field_name("arguments")
    if arguments is None:
        return False
    children = [c for c in arguments.named_children if c.type != "comment"]
    return len(positional_arguments(children)) > 1 or any(key != "obj" for key in keyword_values(children))


def _has_method(callee: str, method: str) -> bool:
    return "." in callee and callee.rsplit(".", 1)[-1] == method


def _type_adapter_finding(
    parsed: ParsedFile, call: Node, qualified: str | None, bindings: dict[str, str]
) -> Finding | None:
    if qualified != TYPE_ADAPTER:
        return None
    enclosing, params = _enclosing_function_info(call)
    if enclosing is None or _is_cached_zero_arg(enclosing, bindings):
        return None
    first = _first_argument(call, "type")
    if first is not None and any(n.type == "identifier" and node_text(n) in params for n in subtree_nodes(first)):
        return None
    return Finding(parsed.path, line_of(call), CHECK_ID, Severity.WARNING, TYPE_ADAPTER_MSG)


def _double_serde_finding(
    parsed: ParsedFile, call: Node, callee: str, qualified: str | None, bindings: dict[str, str]
) -> Finding | None:
    if qualified in JSON_DUMPS and not _has_extra_dump_args(call):
        inner = _first_argument(call, "obj")
        if inner is not None and inner.type == "call" and _has_method(callee_of(inner), "model_dump"):
            return Finding(parsed.path, line_of(call), CHECK_ID, Severity.WARNING, DUMP_JSON_MSG)
    if _has_method(callee, "model_validate"):
        inner = _first_argument(call, "obj")
        inner_q = qualified_callee(callee_of(inner), bindings) if inner is not None and inner.type == "call" else None
        if inner_q in JSON_LOADS:
            return Finding(parsed.path, line_of(call), CHECK_ID, Severity.WARNING, VALIDATE_JSON_MSG)
    return None


def _call_findings(parsed: ParsedFile, bindings: dict[str, str]) -> Iterator[Finding]:
    for call in parsed.nodes_of("call"):
        callee = callee_of(call)
        qualified = qualified_callee(callee, bindings)
        if (adapter_finding := _type_adapter_finding(parsed, call, qualified, bindings)) is not None:
            yield adapter_finding
        if (serde_finding := _double_serde_finding(parsed, call, callee, qualified, bindings)) is not None:
            yield serde_finding


def check_pydantic_perf(parsed: ParsedFile) -> list[Finding]:
    if parsed.language != "python" or is_test_path(PurePath(parsed.path)):
        return []
    bindings = import_bindings(parsed)
    findings = [*_call_findings(parsed, bindings), *settings_secret_findings(parsed, bindings, CHECK_ID)]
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
