from collections.abc import Iterator
from itertools import chain

lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.scattered_settings.rules import (
    is_command_runner_callee,
    is_settings_module_target,
    is_subprocess_callee,
)
from pristine.checks.boundaries.data_flow.scattered_settings.script.process_env import is_env_value_expr
from pristine.checks.boundaries.data_flow.scattered_settings.script.scopes import ScopeTable, script_state_at
from pristine.checks.boundaries.data_flow.scattered_settings.script_sources import (
    CjsSourceTable,
    first_non_comment_child,
    namespace_and_cjs_sources,
    property_key_name,
    resolved_callee_source,
    unwrap_expr,
)
from pristine.clients.script_calls import ScriptScopes
from pristine.syntax.parsing import ParsedFile, line_of

SAFE_OBJECT_CALLS = frozenset(
    {
        "Array.isArray",
        "Boolean",
        "Object.assign",
        "Object.defineProperties",
        "Object.defineProperty",
        "Object.keys",
        "Object.values",
        "Object.entries",
        "Object.freeze",
        "Object.seal",
        "Object.is",
        "Object.hasOwn",
        "Object.getOwnPropertyNames",
        "Object.getPrototypeOf",
        "Object.prototype.hasOwnProperty.call",
        "Reflect.deleteProperty",
        "Reflect.ownKeys",
        "Reflect.set",
        "structuredClone",
    }
)


def _prop_name(parsed: ParsedFile, prop: Node) -> str | None:
    if prop.type == "shorthand_property_identifier":
        return parsed.text_of(prop)
    return property_key_name(parsed, prop.child_by_field_name("key")) if prop.type == "pair" else None


def _object_prop_exprs(parsed: ParsedFile, obj: Node, *, exempt_env_prop: bool) -> Iterator[Node | None]:
    for prop in obj.named_children:
        if exempt_env_prop and _prop_name(parsed, prop) == "env":
            continue
        if prop.type == "shorthand_property_identifier":
            yield prop
        elif prop.type == "pair":
            yield prop.child_by_field_name("value")


def _forwarded_exprs(parsed: ParsedFile, call: Node, *, exempt_env_prop: bool) -> Iterator[Node | None]:
    args = call.child_by_field_name("arguments")
    if args is None:
        return
    for arg in args.named_children:
        yield arg
        inner = unwrap_expr(arg)
        if inner is not None and inner.type == "object":
            yield from _object_prop_exprs(parsed, inner, exempt_env_prop=exempt_env_prop)


def _passes_env(
    parsed: ParsedFile,
    call: Node,
    bindings: dict[str, str],
    scopes: ScriptScopes,
    table: ScopeTable,
    *,
    exempt_env_prop: bool,
) -> bool:
    _, proven, proc_vars = script_state_at(call, table)
    return any(
        is_env_value_expr(parsed, expr, bindings, scopes, proven, proc_vars)
        for expr in _forwarded_exprs(parsed, call, exempt_env_prop=exempt_env_prop)
    )


def _effective_callee_node(parsed: ParsedFile, call: Node) -> Node | None:
    fn = unwrap_expr(call.child_by_field_name("function") or call.child_by_field_name("constructor"))
    if fn is None or fn.type != "call_expression":
        return fn
    outer = "".join((parsed.text_of(fn.child_by_field_name("function")) or "").split()).replace("?.", ".")
    if outer != "promisify" and not outer.endswith(".promisify"):
        return fn
    args = fn.child_by_field_name("arguments")
    inner = unwrap_expr(first_non_comment_child(args)) if args is not None else None
    return inner if inner is not None else fn


def _strip_call_apply(callee: str) -> str:
    if callee.endswith(".call"):
        return callee.removesuffix(".call")
    if callee.endswith(".apply"):
        return callee.removesuffix(".apply")
    return callee


def _is_exempt_script_forward(
    call: Node,
    callee: str,
    bindings: dict[str, str],
    namespaces: frozenset[str],
    cjs: CjsSourceTable,
    scopes: ScriptScopes,
    declared_by_scope: dict[int, set[str]],
) -> bool:
    base_callee = _strip_call_apply(callee)
    head = base_callee.split(".", 1)[0]
    qualified, is_ns = resolved_callee_source(call, head, bindings, namespaces, cjs, scopes, declared_by_scope)
    if callee in SAFE_OBJECT_CALLS or is_subprocess_callee(base_callee, qualified):
        return True
    return is_settings_module_target(qualified, separator="/", include_leaf=is_ns)


def forwarded_process_env_lines(
    parsed: ParsedFile, bindings: dict[str, str], scopes: ScriptScopes, table: ScopeTable
) -> Iterator[int]:
    namespaces, cjs = namespace_and_cjs_sources(parsed)
    declared_by_scope = {scope_id: tl.declared for scope_id, tl in table.items()}
    for call in chain(parsed.nodes_of("call_expression"), parsed.nodes_of("new_expression")):
        raw_callee = parsed.text_of(_effective_callee_node(parsed, call)) or ""
        callee = "".join(raw_callee.split()).replace("?.", ".")
        if _is_exempt_script_forward(call, callee, bindings, namespaces, cjs, scopes, declared_by_scope):
            continue
        exempt_env_prop = is_command_runner_callee(_strip_call_apply(callee))
        if _passes_env(parsed, call, bindings, scopes, table, exempt_env_prop=exempt_env_prop):
            yield line_of(call)
