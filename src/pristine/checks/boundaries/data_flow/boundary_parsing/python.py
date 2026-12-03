from collections import defaultdict
from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, all_nodes, line_of, node_text
from pristine.syntax.python_calls import import_bindings, qualified_callee

CHECK_ID = "SAFE-16"
ROUTE_METHODS = frozenset({"get", "post", "put", "patch", "delete", "options", "head", "api_route"})
RAW_DICT_TYPES = frozenset({"dict", "Dict", "Mapping", "MutableMapping"})
PYDANTIC_VALIDATORS = frozenset(
    {"model_validate", "model_validate_json", "validate_python", "validate_json", "parse_obj"}
)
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


def _has_pydantic_validation(function: Node) -> bool:
    for node in all_nodes(function):
        if node.type != "call":
            continue
        method = callee_of(node).rsplit(".", 1)[-1]
        if method in PYDANTIC_VALIDATORS:
            return True
    return False


def _is_route_decorated(function: Node) -> bool:
    parent = function.parent
    if parent is None or parent.type != "decorated_definition":
        return False
    for child in parent.named_children:
        if child.type != "decorator":
            continue
        expr = child.named_children[0] if child.named_children else None
        if expr is not None and expr.type == "call" and callee_of(expr).rsplit(".", 1)[-1] in ROUTE_METHODS:
            return True
    return False


def _root_type_name(type_node: Node | None) -> str:
    if type_node is None:
        return ""
    inner = type_node.named_children[0] if type_node.type == "type" and type_node.named_children else type_node
    if inner.type == "generic_type" and inner.named_children:
        inner = inner.named_children[0]
    text = node_text(inner) or ""
    return text.rsplit(".", 1)[-1]


def _parameter_name_and_type(param: Node) -> tuple[str, Node | None]:
    if param.type == "typed_parameter":
        name_node = next((child for child in param.named_children if child.type == "identifier"), None)
        return node_text(name_node) or "", param.child_by_field_name("type")
    if param.type == "typed_default_parameter":
        return node_text(param.child_by_field_name("name")) or "", param.child_by_field_name("type")
    return "", None


def _route_findings(parsed: ParsedFile, function: Node) -> Iterator[Finding]:
    params = function.child_by_field_name("parameters")
    for param in [] if params is None else params.named_children:
        name, annotation = _parameter_name_and_type(param)
        if name and _root_type_name(annotation) in RAW_DICT_TYPES:
            message = f"route parameter '{name}' accepts a raw dict; {ROUTE_DICT_FIX}"
            yield Finding(parsed.path, line_of(param), CHECK_ID, Severity.ERROR, message)
    if _has_pydantic_validation(function):
        return
    for node in all_nodes(function):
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
    fn = node.child_by_field_name("function")
    args = node.child_by_field_name("arguments")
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
        obj = node.child_by_field_name("value")
        key = node.child_by_field_name("subscript")
        if obj is not None and obj.type == "identifier" and key is not None and key.type == "string":
            return node_text(obj) or "", node_text(key) or ""
    return _get_call_target(node) if node.type == "call" else None


def _decoded_vars(function: Node, bindings: dict[str, str]) -> dict[str, int]:
    decoded: dict[str, int] = {}
    for node in all_nodes(function):
        if node.type != "assignment":
            continue
        left = node.child_by_field_name("left")
        right = node.child_by_field_name("right")
        name = node_text(left) if left is not None and left.type == "identifier" else None
        if name is not None and _is_json_decode_call(right, bindings):
            decoded.setdefault(name, line_of(node))
    return decoded


def _hand_parse_findings(parsed: ParsedFile, function: Node, bindings: dict[str, str]) -> Iterator[Finding]:
    if _has_pydantic_validation(function):
        return
    decoded = _decoded_vars(function, bindings)
    if not decoded:
        return
    keys_by_var: dict[str, set[str]] = defaultdict(set)
    flagged: set[str] = set()
    for node in all_nodes(function):
        chained = _chained_get_receiver(node)
        if chained in decoded and chained not in flagged:
            flagged.add(chained)
            yield Finding(
                parsed.path,
                line_of(node),
                CHECK_ID,
                Severity.ERROR,
                f"chained '.get().get()' on decoded JSON '{chained}'; {HAND_PARSE_FIX}",
            )
        access = _key_access_target(node)
        if access is not None and access[0] in decoded:
            keys_by_var[access[0]].add(access[1])
    for name, keys in sorted(keys_by_var.items()):
        if name not in flagged and len(keys) >= MIN_HAND_PARSED_KEYS:
            message = f"extracts {len(keys)} keys manually from decoded JSON '{name}'; {HAND_PARSE_FIX}"
            yield Finding(parsed.path, decoded[name], CHECK_ID, Severity.ERROR, message)


def python_boundary_parsing(parsed: ParsedFile) -> Iterator[Finding]:
    bindings = import_bindings(parsed)
    for function in parsed.nodes_of("function_definition"):
        if _is_route_decorated(function):
            yield from _route_findings(parsed, function)
        yield from _hand_parse_findings(parsed, function, bindings)
