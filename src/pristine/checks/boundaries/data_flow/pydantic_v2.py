from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of, node_text, owned_nodes
from pristine.syntax.python_calls import keyword_values, positional_arguments, qualified_callee

MODEL_BASES = frozenset({"pydantic.BaseModel", "pydantic_settings.BaseSettings"})
SCOPE_BREAK = frozenset({"function_definition", "class_definition", "lambda"})
RECEIVER_V1_METHODS = {
    "dict": "use 'model_dump()' in Pydantic v2",
    "json": "use 'model_dump_json()' in Pydantic v2",
    "copy": "use 'model_copy()' in Pydantic v2",
    "schema": "use 'model_json_schema()' in Pydantic v2",
    "schema_json": "use 'json.dumps(Model.model_json_schema())' in Pydantic v2",
}
MODEL_FACTORIES = frozenset({"model_validate", "model_validate_json", "model_construct"})
FIELD_NONE_MSG = "Field(default=None) contradicts non-optional type annotation; make the type optional (T | None) or provide a valid default"


def _inherits_known_model(definition: Node, names: set[str], bindings: dict[str, str]) -> bool:
    bases = definition.child_by_field_name("superclasses")
    return bases is not None and any(
        (raw := node_text(base) or "") in names or (qualified_callee(raw, bindings) or "") in MODEL_BASES
        for base in bases.named_children
    )


def collect_model_classes(parsed: ParsedFile, bindings: dict[str, str]) -> tuple[set[str], set[int]]:
    classes = list(parsed.nodes_of("class_definition"))
    names, node_ids = set[str](), set[int]()
    while True:
        added = [c for c in classes if c.start_byte not in node_ids and _inherits_known_model(c, names, bindings)]
        if not added:
            return names, node_ids
        node_ids.update(c.start_byte for c in added)
        names.update(n for c in added if (n := parsed.text_of(c.child_by_field_name("name"))) is not None)


def _unwrap_type(node: Node | None) -> Node | None:
    while node is not None and node.type in {"type", "parenthesized_expression"} and node.named_children:
        node = node.named_children[0]
    return node


def _generic_parts(parsed: ParsedFile, node: Node) -> tuple[str, list[Node]]:
    if node.type == "generic_type" and len(node.named_children) > 1:
        return (parsed.text_of(node.named_children[0]) or "").rsplit(".", 1)[-1], node.named_children[1].named_children
    if node.type == "subscript" and (base_node := node.child_by_field_name("value")) is not None:
        args = node.children_by_field_name("subscript")
        args = args[0].named_children if len(args) == 1 and args[0].type == "tuple" else args
        return (parsed.text_of(base_node) or "").rsplit(".", 1)[-1], args
    return "", []


def _annotation_model_name(parsed: ParsedFile, type_node: Node | None, model_names: set[str]) -> str | None:
    inner = _unwrap_type(type_node)
    if inner is None:
        return None
    if inner.type == "identifier":
        return name if (name := parsed.text_of(inner) or "") in model_names else None
    if inner.type in {"union_type", "binary_operator"}:
        return next(
            (m for c in inner.named_children if (m := _annotation_model_name(parsed, c, model_names)) is not None),
            None,
        )
    base, args = _generic_parts(parsed, inner)
    return _annotation_model_name(parsed, args[0], model_names) if base in {"Optional", "Annotated"} and args else None


def _is_optional_type(parsed: ParsedFile, type_node: Node | None) -> bool:
    inner = _unwrap_type(type_node)
    if inner is None or inner.type == "none":
        return True
    if inner.type in {"identifier", "attribute"}:
        return (parsed.text_of(inner) or "").rsplit(".", 1)[-1] in {"Any", "object", "None"}
    if inner.type in {"union_type", "binary_operator"}:
        return any(_is_optional_type(parsed, child) for child in inner.named_children)
    base, args = _generic_parts(parsed, inner)
    return (
        base == "Optional"
        or (base == "Union" and any(_is_optional_type(parsed, arg) for arg in args))
        or (base == "Annotated" and bool(args) and _is_optional_type(parsed, args[0]))
    )


def _is_model_construction(node: Node | None, model_names: set[str]) -> bool:
    if node is None or node.type != "call":
        return False
    callee = callee_of(node)
    recv, dot, method = callee.rpartition(".")
    return callee in model_names or (bool(dot) and recv in model_names and method in MODEL_FACTORIES)


def _param_name(parsed: ParsedFile, param: Node) -> str | None:
    node = param.child_by_field_name("name")
    if node is None and param.type == "typed_parameter":
        node = next((c for c in param.named_children if c.type == "identifier"), None)
    return parsed.text_of(node)


def _scope_model_vars(parsed: ParsedFile, scope: Node, model_names: set[str], *, in_model_class: bool) -> set[str]:
    result = {"self", "cls"} if in_model_class else set[str]()
    params = scope.child_by_field_name("parameters")
    result.update(
        name
        for param in (() if params is None else params.named_children)
        if _annotation_model_name(parsed, param.child_by_field_name("type"), model_names) is not None
        and (name := _param_name(parsed, param)) is not None
    )
    for node in owned_nodes(scope.child_by_field_name("body") or scope, SCOPE_BREAK):
        left = node.child_by_field_name("left") if node.type == "assignment" else None
        var = parsed.text_of(left) if left is not None and left.type == "identifier" else None
        if var is not None and (
            _annotation_model_name(parsed, node.child_by_field_name("type"), model_names) is not None
            or _is_model_construction(node.child_by_field_name("right"), model_names)
        ):
            result.add(var)
    return result


def _enclosing_class_id(node: Node) -> int | None:
    parent = node.parent
    while parent is not None and parent.type != "class_definition":
        parent = parent.parent
    return None if parent is None else parent.start_byte


def _receiver_method_findings(
    parsed: ParsedFile, scope: Node, model_names: set[str], model_vars: set[str], check_id: str
) -> Iterator[Finding]:
    for node in owned_nodes(scope.child_by_field_name("body") or scope, SCOPE_BREAK):
        fn = node.child_by_field_name("function") if node.type == "call" else None
        if fn is None or fn.type != "attribute":
            continue
        method = parsed.text_of(fn.child_by_field_name("attribute")) or ""
        obj = fn.child_by_field_name("object")
        obj_text = parsed.text_of(obj) or ""
        if method in RECEIVER_V1_METHODS and (
            obj_text in model_names or obj_text in model_vars or _is_model_construction(obj, model_names)
        ):
            msg = f"deprecated Pydantic v1 method '.{method}()'; {RECEIVER_V1_METHODS[method]}"
            yield Finding(parsed.path, line_of(node), check_id, Severity.ERROR, msg)


def receiver_v1_findings(
    parsed: ParsedFile, model_names: set[str], model_ids: set[int], check_id: str
) -> Iterator[Finding]:
    if not model_names:
        return
    module_vars = _scope_model_vars(parsed, parsed.root, model_names, in_model_class=False)
    yield from _receiver_method_findings(parsed, parsed.root, model_names, module_vars, check_id)
    for fn in parsed.nodes_of("function_definition"):
        fn_vars = module_vars | _scope_model_vars(
            parsed, fn, model_names, in_model_class=_enclosing_class_id(fn) in model_ids
        )
        yield from _receiver_method_findings(parsed, fn, model_names, fn_vars, check_id)


def _field_has_none_default(args_node: Node | None) -> bool:
    if args_node is None:
        return False
    args = args_node.named_children
    if (default := keyword_values(args).get("default")) is not None:
        return default.type == "none"
    pos = positional_arguments(args)
    return bool(pos) and pos[0].type == "none"


def _field_none_finding(parsed: ParsedFile, stmt: Node, bindings: dict[str, str], check_id: str) -> Finding | None:
    assign = stmt.named_children[0] if stmt.type == "expression_statement" and stmt.named_children else stmt
    right = assign.child_by_field_name("right") if assign.type == "assignment" else None
    if right is None or right.type != "call":
        return None
    is_field = (qualified_callee(callee_of(right), bindings) or callee_of(right)).rsplit(".", 1)[-1] == "Field"
    if not is_field or not _field_has_none_default(right.child_by_field_name("arguments")):
        return None
    if _is_optional_type(parsed, assign.child_by_field_name("type")):
        return None
    return Finding(parsed.path, line_of(right), check_id, Severity.ERROR, FIELD_NONE_MSG)


def field_none_findings(
    parsed: ParsedFile, bindings: dict[str, str], model_ids: set[int], check_id: str
) -> Iterator[Finding]:
    bodies = (
        body
        for d in parsed.nodes_of("class_definition")
        if d.start_byte in model_ids and (body := d.child_by_field_name("body")) is not None
    )
    yield from (
        finding
        for body in bodies
        for stmt in body.named_children
        if (finding := _field_none_finding(parsed, stmt, bindings, check_id)) is not None
    )
