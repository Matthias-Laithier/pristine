lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.scattered_settings.python.annotations import (
    py_first_non_comment,
    py_non_comment_children,
    unwrap_parens,
)
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, node_text
from pristine.syntax.python_calls import keyword_values, positional_arguments, qualified_callee

WRAPPER_CALLS = frozenset({"dict", "MappingProxyType", "types.MappingProxyType", "copy.copy", "copy.deepcopy"})
TERNARY_CHILDREN = 3


def _splat_children(node: Node) -> list[Node]:
    return [
        inner
        for child in node.named_children
        if child.type == "dictionary_splat" and (inner := py_first_non_comment(child)) is not None
    ]


def _unwrap_items_call(node: Node) -> Node:
    inner = unwrap_parens(node)
    if inner is None or inner.type != "call":
        return node
    fn = unwrap_parens(inner.child_by_field_name("function"))
    args = inner.child_by_field_name("arguments")
    if (
        fn is not None
        and fn.type == "attribute"
        and node_text(fn.child_by_field_name("attribute")) == "items"
        and args is not None
        and not py_non_comment_children(args)
        and (obj := fn.child_by_field_name("object")) is not None
    ):
        return obj
    return node


def _wrapped_call_targets(node: Node, bindings: dict[str, str]) -> list[Node]:
    if node.type != "call":
        return []
    callee = dotted_name(node.child_by_field_name("function")) or callee_of(node)
    qualified = qualified_callee(callee, bindings)
    if callee in WRAPPER_CALLS or qualified in WRAPPER_CALLS:
        args = node.child_by_field_name("arguments")
        if args is None:
            return []
        pos = [a for a in positional_arguments(py_non_comment_children(args)) if a.type != "dictionary_splat"]
        allow_multi = callee == "copy.deepcopy" or qualified == "copy.deepcopy"
        first = [_unwrap_items_call(pos[0])] if (len(pos) == 1 or (allow_multi and pos)) else []
        return first + _splat_children(args)
    fn = unwrap_parens(node.child_by_field_name("function"))
    if fn is not None and fn.type == "attribute" and node_text(fn.child_by_field_name("attribute")) == "copy":
        args = node.child_by_field_name("arguments")
        if (
            args is not None
            and not py_non_comment_children(args)
            and (obj := fn.child_by_field_name("object")) is not None
        ):
            return [obj]
    return []


def _environ_copy_children(inner: Node, bindings: dict[str, str]) -> list[Node | None]:
    if inner.type == "dictionary":
        return list(_splat_children(inner))
    if inner.type == "dictionary_comprehension":
        return [
            _unwrap_items_call(right)
            for child in inner.named_children
            if child.type == "for_in_clause" and (right := child.child_by_field_name("right")) is not None
        ]
    if inner.type == "binary_operator" and node_text(inner.child_by_field_name("operator")) == "|":
        return [inner.child_by_field_name("left"), inner.child_by_field_name("right")]
    return list(_wrapped_call_targets(inner, bindings))


def dotted_name(node: Node | None) -> str:
    inner = unwrap_parens(node)
    if inner is None:
        return ""
    if inner.type == "identifier":
        return node_text(inner) or ""
    if inner.type == "attribute":
        obj = dotted_name(inner.child_by_field_name("object"))
        attr = node_text(inner.child_by_field_name("attribute")) or ""
        return f"{obj}.{attr}" if obj and attr else ""
    return ""


def is_os_environ_expr(
    node: Node | None,
    bindings: dict[str, str],
    *,
    allow_copy: bool = False,
    shadowed: frozenset[str] | set[str] = frozenset(),
) -> bool:
    inner = unwrap_parens(node)
    if inner is None:
        return False
    if inner.type in {"attribute", "identifier"}:
        text = dotted_name(inner)
        return (
            bool(text)
            and text.split(".", 1)[0] not in shadowed
            and qualified_callee(text, bindings)
            in {
                "os.environ",
                "os.environb",
            }
        )
    if not allow_copy:
        return False
    return any(
        is_os_environ_expr(child, bindings, allow_copy=True, shadowed=shadowed)
        for child in _environ_copy_children(inner, bindings)
    )


def _composite_children(parsed: ParsedFile, inner: Node, bindings: dict[str, str]) -> list[Node | None]:
    if copy_children := _environ_copy_children(inner, bindings):
        return copy_children
    if inner.type == "assignment":
        return [inner.child_by_field_name("right")]
    if inner.type == "named_expression":
        return [inner.child_by_field_name("value")]
    if inner.type == "boolean_operator" and parsed.text_of(inner.child_by_field_name("operator")) == "or":
        return [inner.child_by_field_name("left"), inner.child_by_field_name("right")]
    if inner.type == "conditional_expression" and len(parts := py_non_comment_children(inner)) >= TERNARY_CHILDREN:
        return [parts[0], parts[2]]
    return []


def is_env_source_expr(
    parsed: ParsedFile,
    node: Node | None,
    bindings: dict[str, str],
    active: set[str],
    *,
    has_os: bool,
    shadowed: set[str],
) -> bool:
    inner = unwrap_parens(node)
    if inner is None:
        return False
    if inner.type == "identifier" and (parsed.text_of(inner) or "") in active:
        return True
    if has_os and is_os_environ_expr(inner, bindings, allow_copy=True, shadowed=shadowed):
        return True
    return any(
        is_env_source_expr(parsed, child, bindings, active, has_os=has_os, shadowed=shadowed)
        for child in _composite_children(parsed, inner, bindings)
    )


def assignment_target_and_rhs(parsed: ParsedFile, node: Node) -> tuple[Node | None, Node | None, bool]:
    is_aug = node.type == "augmented_assignment"
    if is_aug and parsed.text_of(node.child_by_field_name("operator")) != "|=":
        return None, None, is_aug
    left = node.child_by_field_name("name" if node.type == "named_expression" else "left")
    right = node.child_by_field_name("value" if node.type == "named_expression" else "right")
    return left, right, is_aug


def update_call_target_and_sources(parsed: ParsedFile, node: Node) -> tuple[str | None, list[Node]]:
    fn = unwrap_parens(node.child_by_field_name("function"))
    if fn is None or fn.type != "attribute" or parsed.text_of(fn.child_by_field_name("attribute")) != "update":
        return None, []
    obj = unwrap_parens(fn.child_by_field_name("object"))
    args = node.child_by_field_name("arguments")
    if obj is None or obj.type != "identifier" or args is None:
        return None, []
    pos = [a for a in positional_arguments(py_non_comment_children(args)) if a.type != "dictionary_splat"]
    return parsed.text_of(obj), pos + _splat_children(args)


def first_key_arg(args: Node) -> Node | None:
    children = py_non_comment_children(args)
    pos = positional_arguments(children)
    return pos[0] if pos else keyword_values(children).get("key")
