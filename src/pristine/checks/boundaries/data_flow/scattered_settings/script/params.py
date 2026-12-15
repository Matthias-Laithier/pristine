lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.scattered_settings.rules import SCRIPT_ENV_PARAM_NAMES
from pristine.checks.boundaries.data_flow.scattered_settings.script.process_env import (
    ENV_INFERRED,
    ENV_NONE,
    ENV_PROVEN,
    is_env_value_expr,
    script_param_env_level,
)
from pristine.checks.boundaries.data_flow.scattered_settings.script.types import (
    is_inferred_callback,
    is_js_env_annotation,
    is_process_env_type,
)
from pristine.checks.boundaries.data_flow.scattered_settings.script_sources import (
    first_non_comment_child,
    property_key_name,
    script_string_literal,
)
from pristine.checks.boundaries.data_flow.scattered_settings.timeline import TimelineEntry
from pristine.clients.script_calls import ScriptScopes
from pristine.syntax.parsing import ParsedFile


def _object_type_props(parsed: ParsedFile, type_ann: Node | None) -> dict[str, str]:
    obj_type = next((c for c in type_ann.named_children if c.type == "object_type"), None) if type_ann else None
    if obj_type is None:
        return {}
    props: dict[str, str] = {}
    for sig in obj_type.named_children:
        if sig.type != "property_signature":
            continue
        key = sig.child_by_field_name("name")
        name = (script_string_literal(key) if key.type == "string" else parsed.text_of(key)) if key else None
        ann = parsed.text_of(sig.child_by_field_name("type"))
        if name is not None and ann is not None:
            props[name] = ann
    return props


def _pattern_entry(parsed: ParsedFile, child: Node) -> tuple[str | None, str | None, Node | None]:
    if child.type == "shorthand_property_identifier_pattern":
        name = parsed.text_of(child)
        return name, name, None
    if child.type == "object_assignment_pattern":
        name = parsed.text_of(child.child_by_field_name("left"))
        return name, name, child.child_by_field_name("right")
    if child.type != "pair_pattern":
        return None, None, None
    prop = property_key_name(parsed, child.child_by_field_name("key"))
    val = child.child_by_field_name("value")
    default = val.child_by_field_name("right") if val is not None and val.type == "assignment_pattern" else None
    target = val.child_by_field_name("left") if val is not None and val.type == "assignment_pattern" else val
    local = parsed.text_of(target) if target is not None and target.type == "identifier" else None
    return local, prop, default


def destructured_env_alias(parsed: ParsedFile, pattern: Node) -> str | None:
    for child in pattern.named_children:
        local, prop, _ = _pattern_entry(parsed, child)
        if prop == "env" and local is not None:
            return local
    return None


def destructured_rest_alias(parsed: ParsedFile, pattern: Node) -> str | None:
    return next(
        (
            parsed.text_of(inner)
            for child in pattern.named_children
            if child.type == "rest_pattern"
            and (inner := first_non_comment_child(child)) is not None
            and inner.type == "identifier"
        ),
        None,
    )


def extract_script_param(parsed: ParsedFile, param: Node) -> tuple[str | None, str | None, Node | None]:
    if param.type == "identifier":
        return parsed.text_of(param), None, None
    if param.type == "assignment_pattern":
        left = param.child_by_field_name("left")
        name = parsed.text_of(left) if left is not None and left.type == "identifier" else None
        return name, None, param.child_by_field_name("right")
    if param.type in {"required_parameter", "optional_parameter"}:
        pattern = param.child_by_field_name("pattern")
        name = parsed.text_of(pattern) if pattern is not None and pattern.type == "identifier" else None
        return name, parsed.text_of(param.child_by_field_name("type")), param.child_by_field_name("value")
    return None, None, None


def _param_object_pattern(param: Node) -> Node | None:
    pattern = (
        param
        if param.type == "object_pattern"
        else (param.child_by_field_name("pattern") or param.child_by_field_name("left"))
    )
    return pattern if pattern is not None and pattern.type == "object_pattern" else None


def _extract_destructured_param_entries(
    parsed: ParsedFile, param: Node
) -> list[tuple[str, str, str | None, Node | None]]:
    pattern = _param_object_pattern(param)
    if pattern is None:
        return []
    prop_types = _object_type_props(parsed, param.child_by_field_name("type"))
    entries: list[tuple[str, str, str | None, Node | None]] = []
    for child in pattern.named_children:
        local, prop, default = _pattern_entry(parsed, child)
        if local is not None and prop is not None:
            entries.append((local, prop, prop_types.get(prop), default))
    return entries


def _destructured_entry_level(
    parsed: ParsedFile,
    prop: str,
    prop_ann: str | None,
    prop_default: Node | None,
    bindings: dict[str, str],
    scopes: ScriptScopes,
    proven: set[str],
    proc_vars: set[str],
) -> int:
    if is_env_value_expr(parsed, prop_default, bindings, scopes, proven, proc_vars) or is_process_env_type(prop_ann):
        return ENV_PROVEN
    if prop in SCRIPT_ENV_PARAM_NAMES and prop_ann is not None and is_js_env_annotation(prop_ann):
        return ENV_INFERRED
    return ENV_NONE


def _seed_rest_param(
    parsed: ParsedFile,
    param: Node,
    bindings: dict[str, str],
    scopes: ScriptScopes,
    proven: set[str],
    proc_vars: set[str],
    events: dict[str, list[TimelineEntry[int]]],
) -> None:
    pattern = _param_object_pattern(param)
    if pattern is None or (rest := destructured_rest_alias(parsed, pattern)) is None:
        return
    default = param.child_by_field_name("value") or param.child_by_field_name("right")
    if is_process_env_type(parsed.text_of(param.child_by_field_name("type"))) or is_env_value_expr(
        parsed, default, bindings, scopes, proven, proc_vars
    ):
        events[rest] = [(-1, None, (), ENV_PROVEN)]


def _seed_single_param(
    parsed: ParsedFile,
    param: Node,
    bindings: dict[str, str],
    scopes: ScriptScopes,
    proven: set[str],
    proc_vars: set[str],
    *,
    inferred_cb: bool,
    events: dict[str, list[TimelineEntry[int]]],
) -> None:
    name, ann, default = extract_script_param(parsed, param)
    if name is not None:
        if ann is None and inferred_cb and not is_env_value_expr(parsed, default, bindings, scopes, proven, proc_vars):
            return
        level = script_param_env_level(parsed, name, ann, default, bindings, scopes, proven, proc_vars)
        if level > ENV_NONE:
            events[name] = [(-1, None, (), level)]
        return
    for local, prop, prop_ann, prop_default in _extract_destructured_param_entries(parsed, param):
        level = _destructured_entry_level(parsed, prop, prop_ann, prop_default, bindings, scopes, proven, proc_vars)
        if level > ENV_NONE:
            events[local] = [(-1, None, (), level)]
    _seed_rest_param(parsed, param, bindings, scopes, proven, proc_vars, events)


def seed_fn_param_events(
    parsed: ParsedFile,
    fn: Node,
    bindings: dict[str, str],
    scopes: ScriptScopes,
    proven: set[str],
    proc_vars: set[str],
) -> dict[str, list[TimelineEntry[int]]]:
    events: dict[str, list[TimelineEntry[int]]] = {}
    params = fn.child_by_field_name("parameters") or fn.child_by_field_name("parameter")
    if params is None:
        return events
    inferred_cb = is_inferred_callback(parsed, fn)
    for param in params.named_children if params.type == "formal_parameters" else [params]:
        _seed_single_param(parsed, param, bindings, scopes, proven, proc_vars, inferred_cb=inferred_cb, events=events)
    return events
