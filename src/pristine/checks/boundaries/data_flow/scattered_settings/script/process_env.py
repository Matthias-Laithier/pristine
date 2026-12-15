lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.scattered_settings.rules import SCRIPT_ENV_PARAM_NAMES
from pristine.checks.boundaries.data_flow.scattered_settings.script.types import (
    is_js_env_annotation,
    is_process_env_type,
)
from pristine.checks.boundaries.data_flow.scattered_settings.script_sources import (
    first_non_comment_child,
    non_comment_children,
    require_module_literal,
    script_string_literal,
    unwrap_expr,
)
from pristine.clients.script_calls import ScriptScopes
from pristine.syntax.parsing import ParsedFile

PROCESS_TARGETS = frozenset({"process", "node:process", "process/default", "node:process/default"})
PROCESS_ENV_IMPORT_TARGETS = frozenset({"process/env", "node:process/env"})
PROCESS_REQUIRE_SOURCES = frozenset({"process", "node:process"})
GLOBAL_OWNERS = frozenset({"globalThis", "global"})
OBJECT_WRAP_CALLS = frozenset({"Object.assign", "Object.freeze", "Object.seal", "structuredClone"})
FALLBACK_OPERATORS = frozenset({"??", "||"})
SCRIPT_NON_MAPPING_LITERALS = frozenset({"string", "template_string", "number", "true", "false", "array"})
ENV_NONE, ENV_INFERRED, ENV_PROVEN = 0, 1, 2


def is_require_process_call(parsed: ParsedFile, node: Node | None) -> bool:
    return require_module_literal(parsed, node) in PROCESS_REQUIRE_SOURCES


def _member_or_index_name(parsed: ParsedFile, node: Node) -> tuple[Node | None, str | None]:
    if node.type == "member_expression":
        return node.child_by_field_name("object"), parsed.text_of(node.child_by_field_name("property"))
    if node.type == "subscript_expression":
        return node.child_by_field_name("object"), script_string_literal(node.child_by_field_name("index"))
    return None, None


def _is_global_process(parsed: ParsedFile, inner: Node, scopes: ScriptScopes) -> bool:
    obj, key = _member_or_index_name(parsed, inner)
    if key != "process" or (owner := unwrap_expr(obj)) is None:
        return False
    owner_name = parsed.text_of(owner) or ""
    return owner_name in GLOBAL_OWNERS and not scopes.is_shadowed(owner, owner_name)


def is_real_process_node(
    parsed: ParsedFile,
    node: Node | None,
    bindings: dict[str, str],
    scopes: ScriptScopes,
    proc_vars: frozenset[str] | set[str] = frozenset(),
) -> bool:
    inner = unwrap_expr(node)
    while inner is not None and inner.type == "assignment_expression":
        inner = unwrap_expr(inner.child_by_field_name("right"))
    if inner is None:
        return False
    if is_require_process_call(parsed, inner) or _is_global_process(parsed, inner, scopes):
        return True
    if inner.type != "identifier" or (name := parsed.text_of(inner)) is None:
        return False
    if name in proc_vars:
        return True
    if scopes.is_shadowed(inner, name, include_imports=False):
        return False
    target = bindings.get(name)
    return target in PROCESS_TARGETS if target is not None else name == "process"


def is_real_process_env(
    parsed: ParsedFile,
    node: Node | None,
    bindings: dict[str, str],
    scopes: ScriptScopes,
    proc_vars: frozenset[str] | set[str] = frozenset(),
) -> bool:
    inner = unwrap_expr(node)
    if inner is None:
        return False
    if inner.type in {"identifier", "shorthand_property_identifier"} and (name := parsed.text_of(inner)) is not None:
        return bindings.get(name) in PROCESS_ENV_IMPORT_TARGETS and not scopes.is_shadowed(
            inner, name, include_imports=False
        )
    obj, key = _member_or_index_name(parsed, inner)
    return key == "env" and is_real_process_node(parsed, obj, bindings, scopes, proc_vars)


def script_param_env_level(
    parsed: ParsedFile,
    name: str,
    ann: str | None,
    default: Node | None,
    bindings: dict[str, str],
    scopes: ScriptScopes,
    proven: set[str],
    proc_vars: set[str],
) -> int:
    if is_env_value_expr(parsed, default, bindings, scopes, proven, proc_vars) or is_process_env_type(ann):
        return ENV_PROVEN
    if name in SCRIPT_ENV_PARAM_NAMES:
        inner_default = unwrap_expr(default)
        if ann is None and inner_default is not None and inner_default.type in SCRIPT_NON_MAPPING_LITERALS:
            return ENV_NONE
        if ann is None or is_js_env_annotation(ann):
            return ENV_INFERRED
        return ENV_NONE
    return ENV_NONE


def _normalized_callee(parsed: ParsedFile, node: Node | None) -> str:
    return "".join((parsed.text_of(node) or "").split()).replace("?.", ".")


def _unwrap_entries_call(parsed: ParsedFile, node: Node) -> Node:
    inner = unwrap_expr(node)
    if inner is None or inner.type != "call_expression":
        return node
    if _normalized_callee(parsed, inner.child_by_field_name("function")) != "Object.entries":
        return node
    args = inner.child_by_field_name("arguments")
    first = first_non_comment_child(args) if args is not None else None
    return first if first is not None else node


def _call_composite_children(parsed: ParsedFile, call: Node) -> list[Node | None]:
    callee = _normalized_callee(parsed, call.child_by_field_name("function"))
    args = call.child_by_field_name("arguments")
    if args is None:
        return []
    if callee in OBJECT_WRAP_CALLS:
        return list[Node | None](non_comment_children(args))
    if callee == "Object.fromEntries" and (first := first_non_comment_child(args)) is not None:
        return [_unwrap_entries_call(parsed, first)]
    return []


def _script_composite_children(parsed: ParsedFile, inner: Node) -> list[Node | None]:
    if inner.type == "object":
        return [first_non_comment_child(child) for child in inner.named_children if child.type == "spread_element"]
    if inner.type == "assignment_expression":
        return [inner.child_by_field_name("right")]
    if inner.type == "call_expression":
        return _call_composite_children(parsed, inner)
    if inner.type == "binary_expression":
        op = parsed.text_of(inner.child_by_field_name("operator"))
        if op in FALLBACK_OPERATORS or op == "&&":
            return [inner.child_by_field_name("right")] + (
                [inner.child_by_field_name("left")] if op in FALLBACK_OPERATORS else []
            )
    if inner.type == "ternary_expression":
        return [inner.child_by_field_name("consequence"), inner.child_by_field_name("alternative")]
    return []


def is_env_value_expr(
    parsed: ParsedFile,
    node: Node | None,
    bindings: dict[str, str],
    scopes: ScriptScopes,
    active: set[str],
    proc_vars: frozenset[str] | set[str] = frozenset(),
) -> bool:
    inner = unwrap_expr(node)
    if inner is None:
        return False
    if is_real_process_env(parsed, inner, bindings, scopes, proc_vars):
        return True
    if inner.type in {"identifier", "shorthand_property_identifier"} and (parsed.text_of(inner) or "") in active:
        return True
    return any(
        is_env_value_expr(parsed, child, bindings, scopes, active, proc_vars)
        for child in _script_composite_children(parsed, inner)
    )


def env_expr_level(
    parsed: ParsedFile,
    value: Node | None,
    bindings: dict[str, str],
    scopes: ScriptScopes,
    active: set[str],
    proven: set[str],
    proc_vars: set[str],
) -> int:
    if is_env_value_expr(parsed, value, bindings, scopes, proven, proc_vars):
        return ENV_PROVEN
    if is_env_value_expr(parsed, value, bindings, scopes, active, proc_vars):
        return ENV_INFERRED
    return ENV_NONE
