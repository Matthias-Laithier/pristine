from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.backend.pydantic_perf.settings_secrets import settings_secret_findings
from pristine.checks.boundaries.backend.settings_providers import call_arg_or_kw, has_cache_decorator
from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of, subtree_nodes
from pristine.syntax.python_calls import import_bindings, keyword_values, positional_arguments, qualified_callee
from pristine.syntax.python_scopes import parameters

CHECK_ID = "SAFE-33"
TYPE_ADAPTER = "pydantic.TypeAdapter"
ADAPTER_BINDINGS = frozenset({"pydantic", TYPE_ADAPTER})
DUMP_BINDINGS = frozenset({"json", "json.dumps"})
JSON_DUMPS = frozenset({"json.dumps"})
JSON_LOADS = frozenset({"json.loads", "orjson.loads"})
TYPE_ADAPTER_MSG = (
    "constructing TypeAdapter inside a function recompiles its Rust schema on every call; hoist it to module scope"
)
DUMP_JSON_MSG = "use '.model_dump_json()' instead of dumping to a dict and re-encoding JSON"
VALIDATE_JSON_MSG = "use '.model_validate_json()' directly instead of 'json.loads()' + 'model_validate()'"
DYNAMIC_FIELD_CALLS = frozenset(
    {"now", "utcnow", "today", "uuid4", "uuid1", "uuid7", "time", "monotonic", "token_hex", "token_urlsafe"}
)
DYNAMIC_DEFAULT_MSG = (
    "Field(default={}()) evaluates once at class definition/import time instead of per instance; use default_factory="
)


def _enclosing_function_info(node: Node) -> tuple[Node | None, set[str]]:
    immediate: Node | None = None
    params: set[str] = set()
    child, parent = node, node.parent
    while parent is not None:
        if parent.type == "function_definition" and child != parent.child_by_field_name("parameters"):
            immediate = immediate or parent
            params.update(parameters(parent))
        child, parent = parent, parent.parent
    return immediate, params


def _has_extra_dump_args(call: Node) -> bool:
    arguments = call.child_by_field_name("arguments")
    if arguments is None:
        return False
    children = [c for c in arguments.named_children if c.type != "comment"]
    return len(positional_arguments(children)) > 1 or any(key != "obj" for key in keyword_values(children))


def _has_method(callee: str, method: str) -> bool:
    return "." in callee and callee.rsplit(".", 1)[-1] == method


def _type_adapter_finding(parsed: ParsedFile, call: Node, bindings: dict[str, str]) -> Finding | None:
    enclosing, params = _enclosing_function_info(call)
    if enclosing is None or (not parameters(enclosing) and has_cache_decorator(parsed, enclosing, bindings)):
        return None
    first = call_arg_or_kw(call, "type")
    if first is not None and any(n.type == "identifier" and parsed.text_of(n) in params for n in subtree_nodes(first)):
        return None
    return Finding(parsed.path, line_of(call), CHECK_ID, Severity.WARNING, TYPE_ADAPTER_MSG)


def _dump_finding(parsed: ParsedFile, call: Node) -> Finding | None:
    if _has_extra_dump_args(call):
        return None
    inner = call_arg_or_kw(call, "obj")
    if inner is not None and inner.type == "call" and _has_method(callee_of(inner), "model_dump"):
        return Finding(parsed.path, line_of(call), CHECK_ID, Severity.WARNING, DUMP_JSON_MSG)
    return None


def _validate_finding(parsed: ParsedFile, call: Node, bindings: dict[str, str]) -> Finding | None:
    inner = call_arg_or_kw(call, "obj")
    inner_q = qualified_callee(callee_of(inner), bindings) if inner is not None and inner.type == "call" else None
    return (
        Finding(parsed.path, line_of(call), CHECK_ID, Severity.WARNING, VALIDATE_JSON_MSG)
        if inner_q in JSON_LOADS
        else None
    )


def _call_findings(parsed: ParsedFile, bindings: dict[str, str], flags: tuple[bool, bool, bool]) -> Iterator[Finding]:
    has_adapter, has_dump, has_validate = flags
    adapter_heads = {k for k, v in bindings.items() if v in ADAPTER_BINDINGS} if has_adapter else set[str]()
    dump_heads = {k for k, v in bindings.items() if v in DUMP_BINDINGS} if has_dump else set[str]()
    if not adapter_heads and not dump_heads and not has_validate:
        return
    for call in parsed.nodes_of("call"):
        callee = callee_of(call)
        head = callee.partition(".")[0]
        if (
            head in adapter_heads
            and qualified_callee(callee, bindings) == TYPE_ADAPTER
            and (f := _type_adapter_finding(parsed, call, bindings)) is not None
        ):
            yield f
        if (
            head in dump_heads
            and qualified_callee(callee, bindings) in JSON_DUMPS
            and (f := _dump_finding(parsed, call)) is not None
        ):
            yield f
        if (
            has_validate
            and _has_method(callee, "model_validate")
            and (f := _validate_finding(parsed, call, bindings)) is not None
        ):
            yield f


def _field_default_node(call: Node) -> Node | None:
    args = call.child_by_field_name("arguments")
    if args is None:
        return None
    if (default_node := keyword_values(args.named_children).get("default")) is not None:
        return default_node
    pos = positional_arguments(args.named_children)
    return pos[0] if pos else None


def _dynamic_field_defaults(parsed: ParsedFile, bindings: dict[str, str]) -> Iterator[Finding]:
    if "Field(" not in parsed.text:
        return
    for call in parsed.nodes_of("call"):
        callee = callee_of(call)
        if (qualified_callee(callee, bindings) or callee) not in {"pydantic.Field", "Field"}:
            continue
        default_node = _field_default_node(call)
        if default_node is None or default_node.type != "call":
            continue
        inner_callee = callee_of(default_node)
        if inner_callee.rsplit(".", 1)[-1] in DYNAMIC_FIELD_CALLS:
            yield Finding(
                parsed.path, line_of(call), CHECK_ID, Severity.ERROR, DYNAMIC_DEFAULT_MSG.format(inner_callee)
            )


def check_pydantic_perf(parsed: ParsedFile) -> list[Finding]:
    if parsed.language != "python" or parsed.is_test:
        return []
    text = parsed.text
    has_adapter = "TypeAdapter" in text and "pydantic" in text
    has_dump = "model_dump" in text and "dumps" in text and "json" in text
    has_validate = "model_validate" in text and "loads" in text and "json" in text
    has_settings = "BaseSettings" in text and "str" in text and "pydantic" in text
    has_field = "Field(" in text and "pydantic" in text
    if not (has_adapter or has_dump or has_validate or has_settings or has_field):
        return []
    bindings = import_bindings(parsed)
    findings = [
        *(
            _call_findings(parsed, bindings, (has_adapter, has_dump, has_validate))
            if (has_adapter or has_dump or has_validate) and parsed.nodes_of("call")
            else ()
        ),
        *(
            settings_secret_findings(parsed, bindings, CHECK_ID)
            if has_settings and parsed.nodes_of("class_definition")
            else ()
        ),
        *(_dynamic_field_defaults(parsed, bindings) if has_field else ()),
    ]
    return sorted(findings, key=lambda finding: finding.line) if len(findings) > 1 else findings


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Pydantic v2 Hot-Path Performance and SecretStr",
    summary=(
        "Function-scoped pydantic.TypeAdapter construction (exempt when given a function parameter), "
        "json/orjson double-serde round-trips with model_dump/model_validate, and plain str secret fields on BaseSettings. "
        "Tests are exempt."
    ),
    run=check_pydantic_perf,
)
