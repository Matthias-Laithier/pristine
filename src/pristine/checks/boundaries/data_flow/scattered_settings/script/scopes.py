from collections.abc import Callable
from dataclasses import dataclass

lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.scattered_settings.js_branches import script_event_order
from pristine.checks.boundaries.data_flow.scattered_settings.script.events import (
    ScopeTable,
    ScopeTimeline,
    append_to_declaring_scope,
    object_assign_target_and_sources,
    owner_scope,
    record_loop_scoped_clear,
)
from pristine.checks.boundaries.data_flow.scattered_settings.script.params import (
    destructured_env_alias,
    destructured_rest_alias,
    seed_fn_param_events,
)
from pristine.checks.boundaries.data_flow.scattered_settings.script.process_env import (
    ENV_NONE,
    ENV_PROVEN,
    env_expr_level,
    is_real_process_node,
)
from pristine.checks.boundaries.data_flow.scattered_settings.timeline import latest_entry_before
from pristine.clients.script_calls import DECLARING_SCOPES, SCOPE_PARAM_FIELDS, ScriptScopes, bound_names
from pristine.syntax.nodes import FUNCTION_KINDS
from pristine.syntax.parsing import ParsedFile
from pristine.syntax.python_scopes import ancestors

LOGICAL_ASSIGN_OPS = frozenset({"??=", "||="})
EnvState = tuple[set[str], set[str], set[str]]


@dataclass(frozen=True)
class _BuildContext:
    parsed: ParsedFile
    bindings: dict[str, str]
    scopes: ScriptScopes
    table: ScopeTable


def _merge_state(
    node: Node, timeline: ScopeTimeline, levels: dict[str, int], proc_vars: set[str], seen: set[str]
) -> None:
    for var in timeline.declared:
        if var in seen:
            continue
        seen.add(var)
        if (
            var in timeline.events
            and (lvl := latest_entry_before(timeline.events[var], node.start_byte, default=ENV_NONE)) > ENV_NONE
        ):
            levels[var] = lvl
        if var in timeline.procs and latest_entry_before(timeline.procs[var], node.start_byte, default=False):
            proc_vars.add(var)


def script_state_at(node: Node, table: ScopeTable) -> EnvState:
    levels, proc_vars, seen = dict[str, int](), set[str](), set[str]()
    for scope in ancestors(node):
        if scope.type in DECLARING_SCOPES and (timeline := table.get(scope.id)) is not None:
            _merge_state(node, timeline, levels, proc_vars, seen)
    proven = {var for var, lvl in levels.items() if lvl == ENV_PROVEN}
    return set(levels), proven, proc_vars


def _object_pattern_target(
    ctx: _BuildContext, left: Node, value: Node | None, state: EnvState
) -> tuple[str | None, int]:
    active, proven, proc_vars = state
    if is_real_process_node(ctx.parsed, value, ctx.bindings, ctx.scopes, proc_vars):
        return destructured_env_alias(ctx.parsed, left), ENV_PROVEN
    if (rhs_level := env_expr_level(ctx.parsed, value, ctx.bindings, ctx.scopes, active, proven, proc_vars)) > ENV_NONE:
        return destructured_rest_alias(ctx.parsed, left), rhs_level
    return None, ENV_NONE


def _record_pattern_assignment(ctx: _BuildContext, node: Node, left: Node, right: Node | None, state: EnvState) -> None:
    alias, lvl = _object_pattern_target(ctx, left, right, state) if left.type == "object_pattern" else (None, ENV_NONE)
    for bound in bound_names(left):
        append_to_declaring_scope(
            node, bound, ctx.table, start_byte=node.end_byte, level=(lvl if bound == alias else ENV_NONE), is_proc=False
        )


def _record_assignment(ctx: _BuildContext, node: Node, state: EnvState) -> None:
    is_aug = node.type == "augmented_assignment_expression"
    if is_aug and ctx.parsed.text_of(node.child_by_field_name("operator")) not in LOGICAL_ASSIGN_OPS:
        return
    left, right = node.child_by_field_name("left"), node.child_by_field_name("right")
    if left is None:
        return
    if left.type != "identifier":
        if not is_aug:
            _record_pattern_assignment(ctx, node, left, right, state)
        return
    if (name := ctx.parsed.text_of(left)) is None:
        return
    active, proven, proc_vars = state
    level = env_expr_level(ctx.parsed, right, ctx.bindings, ctx.scopes, active, proven, proc_vars)
    is_proc = is_real_process_node(ctx.parsed, right, ctx.bindings, ctx.scopes, proc_vars)
    if not (is_aug and level == ENV_NONE and not is_proc):
        append_to_declaring_scope(node, name, ctx.table, start_byte=node.end_byte, level=level, is_proc=is_proc)


def _record_declarator(ctx: _BuildContext, node: Node, state: EnvState) -> None:
    owner = owner_scope(node, is_var=node.parent is not None and node.parent.type == "variable_declaration")
    if owner is None or (timeline := ctx.table.get(owner.id)) is None:
        return
    left, value = node.child_by_field_name("name"), node.child_by_field_name("value")
    if left is None:
        return
    if left.type != "identifier":
        alias, lvl = (
            _object_pattern_target(ctx, left, value, state) if left.type == "object_pattern" else (None, ENV_NONE)
        )
        for bound in bound_names(left):
            timeline.record(
                node, owner, bound, start=node.end_byte, level=(lvl if bound == alias else ENV_NONE), is_proc=False
            )
        return
    if (name := ctx.parsed.text_of(left)) is None:
        return
    active, proven, proc_vars = state
    level = env_expr_level(ctx.parsed, value, ctx.bindings, ctx.scopes, active, proven, proc_vars)
    is_proc = is_real_process_node(ctx.parsed, value, ctx.bindings, ctx.scopes, proc_vars)
    timeline.record(node, owner, name, start=node.end_byte, level=level, is_proc=is_proc)


def _record_object_assign(ctx: _BuildContext, node: Node, state: EnvState) -> None:
    name, sources = object_assign_target_and_sources(ctx.parsed, node)
    if name is None or not sources:
        return
    active, proven, proc_vars = state
    level = max(env_expr_level(ctx.parsed, src, ctx.bindings, ctx.scopes, active, proven, proc_vars) for src in sources)
    if level > ENV_NONE:
        append_to_declaring_scope(node, name, ctx.table, start_byte=node.end_byte, level=level, is_proc=False)


def _record_for_in_clear(ctx: _BuildContext, node: Node, state: EnvState) -> None:
    if ctx.parsed.text_of(node.child_by_field_name("kind")) not in {None, "var"}:
        return
    if (left := node.child_by_field_name("left")) is None:
        return
    body = node.child_by_field_name("body")
    start = body.start_byte if body is not None else left.end_byte
    _, proven, proc_vars = state
    for bound in bound_names(left):
        if body is not None and (bound in proven or bound in proc_vars):
            record_loop_scoped_clear(node, bound, ctx.table, start, body)
        else:
            append_to_declaring_scope(node, bound, ctx.table, start_byte=start, level=ENV_NONE, is_proc=False)


def _seed_declared_names(table: ScopeTable, parsed: ParsedFile) -> None:
    for scope in parsed.nodes_of(*DECLARING_SCOPES):
        for_kind = parsed.text_of(scope.child_by_field_name("kind")) if scope.type == "for_in_statement" else ""
        if for_kind is None:
            continue
        target = (
            scope.child_by_field_name("parameters") or scope.child_by_field_name("parameter")
            if scope.type in FUNCTION_KINDS
            else scope.child_by_field_name(SCOPE_PARAM_FIELDS.get(scope.type, ""))
        )
        owner = owner_scope(scope, is_var=True) if for_kind == "var" else scope
        if owner is not None and owner.id in table:
            table[owner.id].declared.update(bound_names(target))
    for decl in parsed.nodes_of("variable_declarator"):
        owner = owner_scope(decl, is_var=decl.parent is not None and decl.parent.type == "variable_declaration")
        if owner is not None and owner.id in table:
            table[owner.id].declared.update(bound_names(decl.child_by_field_name("name")))
    for named in parsed.nodes_of("function_declaration", "class_declaration"):
        if (owner := owner_scope(named, is_var=False)) is not None and owner.id in table:
            table[owner.id].declared.update(bound_names(named.child_by_field_name("name")))


def build_script_scopes(parsed: ParsedFile, bindings: dict[str, str], scopes: ScriptScopes) -> ScopeTable:
    handlers: dict[str, Callable[[_BuildContext, Node, EnvState], None]] = {
        "variable_declarator": _record_declarator,
        "assignment_expression": _record_assignment,
        "augmented_assignment_expression": _record_assignment,
        "call_expression": _record_object_assign,
        "for_in_statement": _record_for_in_clear,
    }
    table: ScopeTable = {scope.id: ScopeTimeline() for scope in parsed.nodes_of(*DECLARING_SCOPES)}
    _seed_declared_names(table, parsed)
    ctx = _BuildContext(parsed, bindings, scopes, table)
    events = sorted(parsed.nodes_of(*FUNCTION_KINDS, *handlers), key=script_event_order)
    for node in events:
        state = script_state_at(node, table)
        if node.type in FUNCTION_KINDS:
            _, proven, proc_vars = state
            table[node.id].events.update(seed_fn_param_events(parsed, node, bindings, scopes, proven, proc_vars))
        else:
            handlers[node.type](ctx, node, state)
    return table
