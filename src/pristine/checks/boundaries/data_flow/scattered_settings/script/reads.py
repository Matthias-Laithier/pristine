from collections.abc import Iterator
from itertools import chain

lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.scattered_settings.rules import is_script_app_setting, is_settings_file
from pristine.checks.boundaries.data_flow.scattered_settings.script.destructure import (
    destructured_env_lines,
    destructured_param_lines,
)
from pristine.checks.boundaries.data_flow.scattered_settings.script.events import (
    ScopeTable,
    has_any_env_vars,
    is_script_locally_shadowed,
)
from pristine.checks.boundaries.data_flow.scattered_settings.script.forwarding import forwarded_process_env_lines
from pristine.checks.boundaries.data_flow.scattered_settings.script.process_env import (
    is_env_value_expr,
    is_real_process_env,
)
from pristine.checks.boundaries.data_flow.scattered_settings.script.scopes import (
    build_script_scopes,
    script_state_at,
)
from pristine.checks.boundaries.data_flow.scattered_settings.script.types import member_or_subscript_key
from pristine.checks.boundaries.data_flow.scattered_settings.script_sources import (
    first_non_comment_child,
    import_require_bindings,
    script_string_literal,
    unwrap_expr,
)
from pristine.clients.script_calls import ScriptScopes, script_bindings, script_scopes
from pristine.syntax.parsing import ParsedFile, line_of

AMBIENT_DECLARATION_SUFFIXES = (".d.ts", ".d.mts", ".d.cts")
MAP_LOOKUP_METHODS = frozenset({"get", "has"})


def _is_top_level_const(parsed: ParsedFile, decl: Node) -> bool:
    parent = decl.parent
    if parent is None or parent.type != "lexical_declaration" or not (parsed.text_of(parent) or "").startswith("const"):
        return False
    owner = parent.parent
    if owner is None:
        return False
    return owner.type == "program" or (
        owner.type == "export_statement" and owner.parent is not None and owner.parent.type == "program"
    )


def _module_script_string_constants(parsed: ParsedFile) -> dict[str, str]:
    constants: dict[str, str] = {}
    for decl in parsed.nodes_of("variable_declarator"):
        if not _is_top_level_const(parsed, decl):
            continue
        left = decl.child_by_field_name("name")
        val = script_string_literal(unwrap_expr(decl.child_by_field_name("value")))
        if (
            left is not None
            and left.type == "identifier"
            and val is not None
            and (name := parsed.text_of(left)) is not None
        ):
            constants[name] = val
    return constants


def _resolved_script_key(
    parsed: ParsedFile, key_node: Node | None, constants: dict[str, str], table: ScopeTable
) -> str | None:
    inner = unwrap_expr(key_node)
    if (lit := script_string_literal(inner)) is not None:
        return lit
    if inner is None or inner.type != "identifier" or (name := parsed.text_of(inner)) is None:
        return None
    return None if is_script_locally_shadowed(inner, name, table) else constants.get(name)


def _map_call_subject_and_key(
    parsed: ParsedFile, call: Node, constants: dict[str, str], table: ScopeTable
) -> tuple[Node | None, str | None]:
    fn = call.child_by_field_name("function")
    if (
        fn is None
        or fn.type != "member_expression"
        or parsed.text_of(fn.child_by_field_name("property")) not in MAP_LOOKUP_METHODS
    ):
        return None, None
    args = call.child_by_field_name("arguments")
    if args is None or (first := first_non_comment_child(args)) is None:
        return None, None
    return fn.child_by_field_name("object"), _resolved_script_key(parsed, first, constants, table)


def _map_get_lines(
    parsed: ParsedFile,
    bindings: dict[str, str],
    scopes: ScriptScopes,
    table: ScopeTable,
    constants: dict[str, str],
) -> Iterator[int]:
    for call in parsed.nodes_of("call_expression"):
        obj, key = _map_call_subject_and_key(parsed, call, constants, table)
        if key is None:
            continue
        active, _, proc_vars = script_state_at(call, table)
        if is_script_app_setting(key, upper_only=True) and is_env_value_expr(
            parsed, obj, bindings, scopes, active, proc_vars
        ):
            yield line_of(call)


def _is_script_node_read(
    parsed: ParsedFile,
    node: Node,
    bindings: dict[str, str],
    scopes: ScriptScopes,
    table: ScopeTable,
    constants: dict[str, str],
) -> bool:
    idx = unwrap_expr(node.child_by_field_name("index")) if node.type == "subscript_expression" else None
    is_shadowed_key = (
        idx is not None
        and idx.type == "identifier"
        and (idx_name := parsed.text_of(idx)) is not None
        and is_script_locally_shadowed(idx, idx_name, table)
    )
    if (pair := member_or_subscript_key(node, constants, is_shadowed_key=is_shadowed_key)) is None:
        return False
    obj, key = pair
    active, _, proc_vars = script_state_at(node, table)
    if is_real_process_env(parsed, obj, bindings, scopes, proc_vars) and is_script_app_setting(key):
        return True
    return is_script_app_setting(key, upper_only=True) and is_env_value_expr(
        parsed, obj, bindings, scopes, active, proc_vars
    )


def _in_operator_lines(
    parsed: ParsedFile,
    bindings: dict[str, str],
    scopes: ScriptScopes,
    table: ScopeTable,
    constants: dict[str, str],
) -> Iterator[int]:
    for expr in parsed.nodes_of("binary_expression"):
        if parsed.text_of(expr.child_by_field_name("operator")) != "in":
            continue
        left, right = expr.child_by_field_name("left"), expr.child_by_field_name("right")
        key = _resolved_script_key(parsed, left, constants, table)
        if key is None:
            continue
        active, _, proc_vars = script_state_at(expr, table)
        if (is_real_process_env(parsed, right, bindings, scopes, proc_vars) and is_script_app_setting(key)) or (
            is_script_app_setting(key, upper_only=True)
            and is_env_value_expr(parsed, right, bindings, scopes, active, proc_vars)
        ):
            yield line_of(expr)


def script_read_lines(parsed: ParsedFile) -> list[int]:
    if (
        parsed.is_test
        or parsed.pure_path.name.endswith(AMBIENT_DECLARATION_SUFFIXES)
        or is_settings_file(parsed, allow_tool_configs=True)
    ):
        return []
    bindings = {**script_bindings(parsed), **import_require_bindings(parsed)}
    scopes = script_scopes(parsed)
    table = build_script_scopes(parsed, bindings, scopes)
    has_env_vars = has_any_env_vars(table)
    has_process = "process" in parsed.text or any(v in {"process/env", "node:process/env"} for v in bindings.values())
    lines: set[int] = set(destructured_param_lines(parsed, bindings, scopes, table))
    if not has_process and not has_env_vars:
        return sorted(lines)
    constants = _module_script_string_constants(parsed)
    lines.update(forwarded_process_env_lines(parsed, bindings, scopes, table))
    lines.update(destructured_env_lines(parsed, bindings, scopes, table))
    lines.update(_map_get_lines(parsed, bindings, scopes, table, constants))
    lines.update(_in_operator_lines(parsed, bindings, scopes, table, constants))
    for node in chain(parsed.nodes_of("member_expression"), parsed.nodes_of("subscript_expression")):
        if _is_script_node_read(parsed, node, bindings, scopes, table, constants):
            lines.add(line_of(node))
    return sorted(lines)
