from collections.abc import Callable, Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.scattered_settings.rules import is_script_app_setting
from pristine.checks.boundaries.data_flow.scattered_settings.script.process_env import (
    is_env_value_expr,
    is_real_process_env,
    is_real_process_node,
)
from pristine.checks.boundaries.data_flow.scattered_settings.script.scopes import ScopeTable, script_state_at
from pristine.checks.boundaries.data_flow.scattered_settings.script.types import is_process_env_type
from pristine.checks.boundaries.data_flow.scattered_settings.script_sources import property_key_name
from pristine.clients.script_calls import ScriptScopes
from pristine.syntax.nodes import FUNCTION_KINDS
from pristine.syntax.parsing import ParsedFile, line_of


def _shorthand_key(parsed: ParsedFile, child: Node) -> str | None:
    return parsed.text_of(child)


def _assignment_key(parsed: ParsedFile, child: Node) -> str | None:
    left = child.child_by_field_name("left")
    return parsed.text_of(left) if left is not None and left.type == "shorthand_property_identifier_pattern" else None


def _pair_key(parsed: ParsedFile, child: Node) -> str | None:
    return property_key_name(parsed, child.child_by_field_name("key"))


DESTRUCTURE_KEY_READERS: dict[str, Callable[[ParsedFile, Node], str | None]] = {
    "shorthand_property_identifier_pattern": _shorthand_key,
    "object_assignment_pattern": _assignment_key,
    "pair_pattern": _pair_key,
}


def _is_discarded_pair(parsed: ParsedFile, child: Node) -> bool:
    if child.type != "pair_pattern":
        return False
    value = child.child_by_field_name("value")
    return value is not None and value.type == "identifier" and (parsed.text_of(value) or "").startswith("_")


def destructured_keys(parsed: ParsedFile, pattern: Node) -> list[str]:
    has_rest = any(child.type == "rest_pattern" for child in pattern.named_children)
    return [
        name
        for child in pattern.named_children
        if not (has_rest and _is_discarded_pair(parsed, child))
        and (reader := DESTRUCTURE_KEY_READERS.get(child.type)) is not None
        and (name := reader(parsed, child)) is not None
    ]


def _env_pair_pattern(parsed: ParsedFile, child: Node) -> Node | None:
    if child.type != "pair_pattern" or _pair_key(parsed, child) != "env":
        return None
    val = child.child_by_field_name("value")
    if val is not None and val.type == "assignment_pattern":
        val = val.child_by_field_name("left")
    return val if val is not None and val.type == "object_pattern" else None


def _nested_process_env_keys(parsed: ParsedFile, pattern: Node) -> list[str]:
    for child in pattern.named_children:
        if (nested := _env_pair_pattern(parsed, child)) is not None:
            return destructured_keys(parsed, nested)
    return []


def _is_destructured_env_read(
    parsed: ParsedFile,
    node: Node,
    left: Node | None,
    value: Node | None,
    bindings: dict[str, str],
    scopes: ScriptScopes,
    table: ScopeTable,
) -> bool:
    if left is None or left.type != "object_pattern" or value is None:
        return False
    active, _, proc_vars = script_state_at(node, table)
    if is_real_process_node(parsed, value, bindings, scopes, proc_vars):
        return any(is_script_app_setting(k) for k in _nested_process_env_keys(parsed, left))
    keys = destructured_keys(parsed, left)
    if is_real_process_env(parsed, value, bindings, scopes, proc_vars):
        return any(is_script_app_setting(k) for k in keys)
    if is_env_value_expr(parsed, value, bindings, scopes, active, proc_vars):
        return any(is_script_app_setting(k, upper_only=True) for k in keys)
    return False


def destructured_env_lines(
    parsed: ParsedFile, bindings: dict[str, str], scopes: ScriptScopes, table: ScopeTable
) -> Iterator[int]:
    for node in parsed.nodes_of("variable_declarator", "assignment_expression"):
        left = node.child_by_field_name("name" if node.type == "variable_declarator" else "left")
        value = node.child_by_field_name("value" if node.type == "variable_declarator" else "right")
        if _is_destructured_env_read(parsed, node, left, value, bindings, scopes, table):
            yield line_of(node)


def _has_upper_setting(keys: list[str]) -> bool:
    return any(is_script_app_setting(k, upper_only=True) for k in keys)


def destructured_param_lines(
    parsed: ParsedFile, bindings: dict[str, str], scopes: ScriptScopes, table: ScopeTable
) -> Iterator[int]:
    for param in parsed.nodes_of("required_parameter", "optional_parameter", "assignment_pattern"):
        parent = param.parent
        if parent is None or parent.type != "formal_parameters" or parent.parent is None:
            continue
        if parent.parent.type not in FUNCTION_KINDS:
            continue
        pattern = param.child_by_field_name("pattern") or param.child_by_field_name("left")
        if pattern is None or pattern.type != "object_pattern":
            continue
        default = param.child_by_field_name("value") or param.child_by_field_name("right")
        _, proven, proc_vars = script_state_at(param, table)
        is_env_param = is_process_env_type(parsed.text_of(param.child_by_field_name("type"))) or is_env_value_expr(
            parsed, default, bindings, scopes, proven, proc_vars
        )
        if is_env_param and _has_upper_setting(destructured_keys(parsed, pattern)):
            yield line_of(param)
