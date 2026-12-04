from collections import defaultdict
from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.boundary_parsing.python_types import (
    contains_raw_dict,
    is_dependency_param,
    parameter_name_and_type,
)
from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of, node_text, owned_nodes
from pristine.syntax.python_calls import import_bindings, qualified_callee

CHECK_ID = "SAFE-16"
ROUTE_METHODS = frozenset({"get", "post", "put", "patch", "delete", "options", "head", "api_route"})
ROUTE_RECEIVERS = frozenset({"app", "router", "bp"})
ROUTE_RECEIVER_SUFFIXES = ("_app", "_router", "_bp")
WEB_FRAMEWORKS = frozenset({"fastapi", "starlette", "flask", "litestar", "sanic", "quart", "aiohttp", "bottle"})
PYDANTIC_VALIDATORS = frozenset(
    {"model_validate", "model_validate_json", "validate_python", "validate_json", "parse_obj"}
)
SCOPE_BREAK_KINDS = frozenset({"function_definition", "lambda"})
MIN_HAND_PARSED_KEYS = 3
ROUTE_DICT_FIX = "define a Pydantic BaseModel for the request body instead of accepting a raw dict"
ROUTE_JSON_FIX = "declare a Pydantic BaseModel parameter or validate with model_validate instead of raw request.json()"
HAND_PARSE_FIX = (
    "parse external JSON with a Pydantic BaseModel (model_validate / model_validate_json) instead of hand-parsing dicts"
)


def _unwrap_await(node: Node | None) -> Node | None:
    while node is not None and node.type in {"await", "parenthesized_expression"}:
        node = node.named_children[0] if node.named_children else None
    return node


def _is_json_decode_call(node: Node | None, bindings: dict[str, str]) -> bool:
    call = _unwrap_await(node)
    if call is None or call.type != "call":
        return False
    callee = callee_of(call)
    qualified = qualified_callee(callee, bindings)
    return qualified in {"json.loads", "json.load", "orjson.loads", "ujson.loads"} or callee.endswith(".json")


def _identifier_args(call: Node) -> Iterator[str]:
    args = call.child_by_field_name("arguments")
    for arg in [] if args is None else args.named_children:
        if arg.type == "identifier" and (name := node_text(arg)) is not None:
            yield name


def _validated_var_names(function: Node) -> tuple[bool, set[str]]:
    has_direct_validation = False
    validated_vars: set[str] = set()
    for node in owned_nodes(function, SCOPE_BREAK_KINDS):
        if node.type == "call" and callee_of(node).rsplit(".", 1)[-1] in PYDANTIC_VALIDATORS:
            has_direct_validation = True
            validated_vars.update(_identifier_args(node))
    return has_direct_validation, validated_vars


def _is_route_decorator_expr(expr: Node | None, bindings: dict[str, str], *, has_web_import: bool) -> bool:
    if expr is None or expr.type != "call":
        return False
    callee = callee_of(expr)
    receiver, dot, method = callee.rpartition(".")
    if not dot or method not in ROUTE_METHODS:
        return False
    qualified = qualified_callee(callee, bindings)
    if qualified is not None and qualified.partition(".")[0] not in WEB_FRAMEWORKS:
        return False
    tail = receiver.rsplit(".", 1)[-1].lower()
    return tail in ROUTE_RECEIVERS or tail.endswith(ROUTE_RECEIVER_SUFFIXES) or has_web_import


def _is_route_decorated(function: Node, bindings: dict[str, str], *, has_web_import: bool) -> bool:
    parent = function.parent
    if parent is None or parent.type != "decorated_definition":
        return False
    return any(
        _is_route_decorator_expr(
            child.named_children[0] if child.named_children else None, bindings, has_web_import=has_web_import
        )
        for child in parent.named_children
        if child.type == "decorator"
    )


def _route_findings(parsed: ParsedFile, function: Node, bindings: dict[str, str]) -> Iterator[Finding]:
    params = function.child_by_field_name("parameters")
    for param in [] if params is None else params.named_children:
        name, annotation = parameter_name_and_type(param)
        if name and not is_dependency_param(param, annotation, bindings) and contains_raw_dict(annotation):
            message = f"route parameter '{name}' accepts a raw dict; {ROUTE_DICT_FIX}"
            yield Finding(parsed.path, line_of(param), CHECK_ID, Severity.ERROR, message)
    has_validation, _ = _validated_var_names(function)
    if has_validation:
        return
    for node in owned_nodes(function, SCOPE_BREAK_KINDS):
        if node.type == "call" and callee_of(node).endswith(".json"):
            message = f"route reads '{callee_of(node)}()' without Pydantic validation; {ROUTE_JSON_FIX}"
            yield Finding(parsed.path, line_of(node), CHECK_ID, Severity.ERROR, message)


def _chained_get_receiver(node: Node) -> str | None:
    if node.type != "call":
        return None
    fn = node.child_by_field_name("function")
    if fn is None or fn.type != "attribute" or node_text(fn.child_by_field_name("attribute")) != "get":
        return None
    inner = fn.child_by_field_name("object")
    if inner is None or inner.type != "call":
        return None
    inner_fn = inner.child_by_field_name("function")
    if (
        inner_fn is None
        or inner_fn.type != "attribute"
        or node_text(inner_fn.child_by_field_name("attribute")) != "get"
    ):
        return None
    root = inner_fn.child_by_field_name("object")
    return node_text(root) if root is not None and root.type == "identifier" else None


def _get_call_target(node: Node) -> tuple[str, str] | None:
    fn, args = node.child_by_field_name("function"), node.child_by_field_name("arguments")
    if fn is None or fn.type != "attribute" or node_text(fn.child_by_field_name("attribute")) != "get":
        return None
    if args is None or not args.named_children or args.named_children[0].type != "string":
        return None
    obj = fn.child_by_field_name("object")
    return (
        None
        if obj is None or obj.type != "identifier"
        else (node_text(obj) or "", node_text(args.named_children[0]) or "")
    )


def _key_access_target(node: Node) -> tuple[str, str] | None:
    if node.type == "subscript":
        obj, key = node.child_by_field_name("value"), node.child_by_field_name("subscript")
        if obj is not None and obj.type == "identifier" and key is not None and key.type == "string":
            return node_text(obj) or "", node_text(key) or ""
    return _get_call_target(node) if node.type == "call" else None


def _decoded_vars(function: Node, bindings: dict[str, str]) -> dict[str, int]:
    decoded: dict[str, int] = {}
    for node in owned_nodes(function, SCOPE_BREAK_KINDS):
        if node.type != "assignment":
            continue
        left, right = node.child_by_field_name("left"), node.child_by_field_name("right")
        name = node_text(left) if left is not None and left.type == "identifier" else None
        if name is not None and _is_json_decode_call(right, bindings):
            decoded.setdefault(name, line_of(node))
    return decoded


def _hand_parse_findings(parsed: ParsedFile, function: Node, bindings: dict[str, str]) -> Iterator[Finding]:
    decoded = _decoded_vars(function, bindings)
    if not decoded:
        return
    _, validated_vars = _validated_var_names(function)
    unvalidated = {name: line for name, line in decoded.items() if name not in validated_vars}
    if not unvalidated:
        return
    keys_by_var: dict[str, set[str]] = defaultdict(set)
    flagged: set[str] = set()
    for node in owned_nodes(function, SCOPE_BREAK_KINDS):
        chained = _chained_get_receiver(node)
        if chained in unvalidated and chained not in flagged:
            flagged.add(chained)
            message = f"chained '.get().get()' on decoded JSON '{chained}'; {HAND_PARSE_FIX}"
            yield Finding(parsed.path, line_of(node), CHECK_ID, Severity.ERROR, message)
        access = _key_access_target(node)
        if access is not None and access[0] in unvalidated:
            keys_by_var[access[0]].add(access[1])
    for name, keys in sorted(keys_by_var.items()):
        if name not in flagged and len(keys) >= MIN_HAND_PARSED_KEYS:
            message = f"extracts {len(keys)} keys manually from decoded JSON '{name}'; {HAND_PARSE_FIX}"
            yield Finding(parsed.path, unvalidated[name], CHECK_ID, Severity.ERROR, message)


def python_boundary_parsing(parsed: ParsedFile) -> Iterator[Finding]:
    bindings = import_bindings(parsed)
    has_web_import = any(target.partition(".")[0] in WEB_FRAMEWORKS for target in bindings.values())
    for function in parsed.nodes_of("function_definition"):
        if _is_route_decorated(function, bindings, has_web_import=has_web_import):
            yield from _route_findings(parsed, function, bindings)
        yield from _hand_parse_findings(parsed, function, bindings)
