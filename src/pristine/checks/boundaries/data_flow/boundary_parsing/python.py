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
from pristine.syntax.python_scopes import ancestors

CHECK_ID = "SAFE-16"
ROUTE_METHODS = frozenset({"get", "post", "put", "patch", "delete", "options", "head", "api_route"})
ROUTE_RECEIVERS = frozenset({"app", "router", "bp"})
ROUTE_RECEIVER_SUFFIXES = ("_app", "_router", "_bp")
WEB_FRAMEWORKS = frozenset({"fastapi", "starlette", "flask", "litestar", "sanic", "quart", "aiohttp", "bottle"})
JSON_DECODE_CALLS = frozenset({"json.loads", "json.load", "orjson.loads", "ujson.loads"})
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


def _error(path: str, line: int, message: str) -> Finding:
    return Finding(path, line, CHECK_ID, Severity.ERROR, message)


def _is_json_decode_call(node: Node | None, bindings: dict[str, str]) -> bool:
    while node is not None and node.type in {"await", "parenthesized_expression"}:
        node = node.named_children[0] if node.named_children else None
    if node is None or node.type != "call":
        return False
    callee = callee_of(node)
    return callee.endswith(".json") or qualified_callee(callee, bindings) in JSON_DECODE_CALLS


def _identifier_args(call: Node) -> Iterator[str]:
    args = call.child_by_field_name("arguments")
    for arg in () if args is None else args.named_children:
        if arg.type == "identifier" and (name := node_text(arg)) is not None:
            yield name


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


def _is_route_decorated(decorated: Node, bindings: dict[str, str], *, has_web_import: bool) -> bool:
    return any(
        _is_route_decorator_expr(
            child.named_children[0] if child.named_children else None, bindings, has_web_import=has_web_import
        )
        for child in decorated.named_children
        if child.type == "decorator"
    )


def _route_findings(
    parsed: ParsedFile, function: Node, bindings: dict[str, str], *, check_json: bool
) -> Iterator[Finding]:
    params = function.child_by_field_name("parameters")
    for param in () if params is None else params.named_children:
        name, annotation = parameter_name_and_type(param)
        if name and not is_dependency_param(param, annotation, bindings) and contains_raw_dict(annotation):
            yield _error(parsed.path, line_of(param), f"route parameter '{name}' accepts a raw dict; {ROUTE_DICT_FIX}")
    if not check_json or "json" not in (parsed.text_of(function) or ""):
        return
    json_calls: list[tuple[int, str]] = []
    for node in owned_nodes(function, SCOPE_BREAK_KINDS):
        if node.type != "call":
            continue
        callee = callee_of(node)
        if callee.rsplit(".", 1)[-1] in PYDANTIC_VALIDATORS:
            return
        if callee.endswith(".json"):
            json_calls.append((line_of(node), callee))
    for line, callee in json_calls:
        yield _error(parsed.path, line, f"route reads '{callee}()' without Pydantic validation; {ROUTE_JSON_FIX}")


def _get_receiver(node: Node) -> Node | None:
    fn = node.child_by_field_name("function")
    if fn is None or fn.type != "attribute" or node_text(fn.child_by_field_name("attribute")) != "get":
        return None
    return fn.child_by_field_name("object")


def _chained_get_receiver(node: Node) -> str | None:
    inner = _get_receiver(node)
    root = _get_receiver(inner) if inner is not None and inner.type == "call" else None
    return node_text(root) if root is not None and root.type == "identifier" else None


def _key_access_target(node: Node) -> tuple[str, str] | None:
    if node.type == "subscript":
        obj, key = node.child_by_field_name("value"), node.child_by_field_name("subscript")
        return (
            (node_text(obj) or "", node_text(key) or "")
            if obj is not None and obj.type == "identifier" and key is not None and key.type == "string"
            else None
        )
    obj, args = _get_receiver(node), node.child_by_field_name("arguments")
    first = args.named_children[0] if args is not None and args.named_children else None
    if obj is None or obj.type != "identifier" or first is None or first.type != "string":
        return None
    return node_text(obj) or "", node_text(first) or ""


def _collect_hand_parse(
    function: Node, decoded: dict[str, int]
) -> tuple[set[str], list[tuple[int, str]], dict[str, set[str]]]:
    validated: set[str] = set()
    chained_hits: list[tuple[int, str]] = []
    keys_by_var: dict[str, set[str]] = defaultdict(set)
    for node in owned_nodes(function, SCOPE_BREAK_KINDS):
        if node.type not in {"call", "subscript"}:
            continue
        if node.type == "call" and callee_of(node).rsplit(".", 1)[-1] in PYDANTIC_VALIDATORS:
            validated.update(_identifier_args(node))
        if node.type == "call" and (chained := _chained_get_receiver(node)) in decoded:
            chained_hits.append((line_of(node), chained))
        if (access := _key_access_target(node)) is not None and access[0] in decoded:
            keys_by_var[access[0]].add(access[1])
    return validated, chained_hits, keys_by_var


def _hand_parse_findings(parsed: ParsedFile, function: Node, decoded: dict[str, int]) -> Iterator[Finding]:
    validated, chained_hits, keys_by_var = _collect_hand_parse(function, decoded)
    flagged: set[str] = set()
    for line, name in chained_hits:
        if name not in validated and name not in flagged:
            flagged.add(name)
            yield _error(parsed.path, line, f"chained '.get().get()' on decoded JSON '{name}'; {HAND_PARSE_FIX}")
    for name, keys in sorted(keys_by_var.items()):
        if name not in validated and name not in flagged and len(keys) >= MIN_HAND_PARSED_KEYS:
            msg = f"extracts {len(keys)} keys manually from decoded JSON '{name}'; {HAND_PARSE_FIX}"
            yield _error(parsed.path, decoded[name], msg)


def _decoded_by_function(parsed: ParsedFile, bindings: dict[str, str]) -> dict[Node, dict[str, int]]:
    decoded_by_fn: dict[Node, dict[str, int]] = defaultdict(dict)
    for node in parsed.nodes_of("assignment"):
        if not _is_json_decode_call(node.child_by_field_name("right"), bindings):
            continue
        left = node.child_by_field_name("left")
        if left is None or left.type != "identifier":
            continue
        scope = next((parent for parent in ancestors(node) if parent.type in SCOPE_BREAK_KINDS), None)
        if scope is not None and scope.type == "function_definition":
            decoded_by_fn[scope].setdefault(parsed.text_of(left) or "", line_of(node))
    return decoded_by_fn


def python_boundary_parsing(parsed: ParsedFile) -> Iterator[Finding]:
    bindings, has_json = import_bindings(parsed), "json" in parsed.text
    findings: list[Finding] = []
    decorated_nodes = parsed.nodes_of("decorated_definition")
    has_web = bool(decorated_nodes) and any(t.partition(".")[0] in WEB_FRAMEWORKS for t in bindings.values())
    for decorated in decorated_nodes:
        fn = decorated.child_by_field_name("definition")
        if (
            fn is not None
            and fn.type == "function_definition"
            and _is_route_decorated(decorated, bindings, has_web_import=has_web)
        ):
            findings.extend(_route_findings(parsed, fn, bindings, check_json=has_json))
    if has_json and "call" in parsed.nodes_by_type:
        for fn, decoded in _decoded_by_function(parsed, bindings).items():
            findings.extend(_hand_parse_findings(parsed, fn, decoded))
    yield from sorted(findings, key=lambda finding: finding.line)
