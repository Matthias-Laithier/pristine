lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.scattered_settings.python.annotations import (
    ENV_NONE,
    ENV_PROVEN,
    is_non_mapping_literal,
    param_env_level,
    param_info,
)
from pristine.checks.boundaries.data_flow.scattered_settings.python.bindings import (
    BODY_EVENT_KINDS,
    PYTHON_FUNCTION_KINDS,
    PYTHON_SCOPE_KINDS,
    binding_identifiers,
    block_shadowed_names,
    is_in_pytest_hook,
    outer_declared_names,
    py_event_order,
    with_bound_names,
)
from pristine.checks.boundaries.data_flow.scattered_settings.python.events import (
    EnvEvents,
    PyBodyContext,
    record_py_assignment,
    record_py_clears,
    record_py_env_level,
    record_py_update_call,
)
from pristine.checks.boundaries.data_flow.scattered_settings.python.expressions import is_env_source_expr
from pristine.checks.boundaries.data_flow.scattered_settings.python.imports import (
    bindings_at,
    split_local_import_targets,
)
from pristine.checks.boundaries.data_flow.scattered_settings.timeline import latest_entry_before
from pristine.syntax.parsing import ParsedFile, function_name
from pristine.syntax.python_scopes import ancestors, own_nodes

STOP_SCOPES = PYTHON_FUNCTION_KINDS | {"class_definition"}
EnvScopes = dict[int, tuple[EnvEvents, set[str]]]


def _record_for_header_clears(ctx: PyBodyContext, node: Node) -> None:
    left, body = node.child_by_field_name("left"), node.child_by_field_name("body")
    start = body.start_byte if body is not None else node.start_byte
    for bound in binding_identifiers(ctx.parsed, left):
        is_proven = (
            latest_entry_before(ctx.events[bound], node.start_byte, default=ENV_NONE) == ENV_PROVEN
            if bound in ctx.events
            else bound not in ctx.declared and ctx.outer[0].get(bound, ENV_NONE) == ENV_PROVEN
        )
        if body is not None and is_proven:
            ctx.mark_local(bound)
            ctx.events.setdefault(bound, []).append((start, (body.start_byte, body.end_byte), (), ENV_NONE))
        else:
            record_py_clears(ctx, node, {bound}, start)


def _record_non_assignment(ctx: PyBodyContext, node: Node) -> None:
    if node.type == "for_statement":
        _record_for_header_clears(ctx, node)
    elif node.type == "with_statement":
        inner = node.child_by_field_name("body")
        record_py_clears(
            ctx, node, with_bound_names(ctx.parsed, node), (inner.start_byte if inner else node.start_byte)
        )
    elif node.type in {"import_statement", "import_from_statement"} and ctx.body.type != "module":
        cleared, proven = split_local_import_targets(node)
        record_py_clears(ctx, node, cleared, node.end_byte, mark_declared=False)
        for name in proven:
            record_py_env_level(ctx, node, name, ENV_PROVEN)
    elif (
        node.type in {"function_definition", "class_definition"}
        and (name := ctx.parsed.text_of(node.child_by_field_name("name"))) is not None
    ):
        record_py_clears(ctx, node, {name}, node.start_byte)


def _record_body_assignments(ctx: PyBodyContext) -> None:
    nodes = sorted(own_nodes(ctx.body, STOP_SCOPES, kinds=BODY_EVENT_KINDS), key=py_event_order)
    for node in nodes:
        if node.type in {"assignment", "augmented_assignment", "named_expression"}:
            record_py_assignment(ctx, node)
        elif node.type == "call":
            record_py_update_call(ctx, node)
        else:
            _record_non_assignment(ctx, node)


def _merge_scope_levels(
    node: Node,
    events: EnvEvents,
    declared: set[str],
    levels: dict[str, int],
    shadowed: set[str],
    seen: set[str],
    *,
    is_module: bool,
) -> None:
    for var in declared | events.keys():
        if var in seen:
            continue
        level = latest_entry_before(events[var], node.start_byte, default=-1) if var in events else -1
        if level > ENV_NONE:
            seen.add(var)
            levels[var] = level
        elif var in declared and (not is_module or level == ENV_NONE):
            seen.add(var)
            shadowed.add(var)
        elif level == ENV_NONE:
            seen.add(var)


def _collect_scope_levels(parsed: ParsedFile, node: Node, scopes: EnvScopes) -> tuple[dict[str, int], set[str]]:
    levels, shadowed = dict[str, int](), block_shadowed_names(parsed, node, stop_at_function=False)
    seen = set(shadowed)
    for scope in ancestors(node):
        if scope.type not in PYTHON_SCOPE_KINDS:
            continue
        if scope.type == "function_definition" and function_name(scope).startswith("pytest_"):
            return {}, set()
        events, declared = scopes.get(scope.id, ({}, set()))
        _merge_scope_levels(node, events, declared, levels, shadowed, seen, is_module=scope.type == "module")
    return levels, shadowed


def _seed_fn_params(
    parsed: ParsedFile,
    fn: Node,
    bindings: dict[str, str],
    outer: tuple[dict[str, int], set[str]],
    *,
    has_os: bool,
) -> tuple[EnvEvents, set[str]]:
    events, declared = EnvEvents(), set[str]()
    params = fn.child_by_field_name("parameters")
    infos = [param_info(parsed, p) for p in (params.named_children if params is not None else ())]
    is_wsgi, is_lambda = any(name == "start_response" for name, _, _ in infos), fn.type == "lambda"
    outer_levels, outer_shadowed = outer
    outer_proven = {var for var, lvl in outer_levels.items() if lvl == ENV_PROVEN}
    import_shadowed = outer_shadowed | set(outer_levels)
    for name, ann, default in infos:
        if name is None:
            continue
        declared.add(name)
        if ann is None and is_non_mapping_literal(default):
            continue
        default_is_env = is_env_source_expr(
            parsed, default, bindings, outer_proven, has_os=has_os, shadowed=import_shadowed
        )
        level = param_env_level(name, ann, default_is_env=default_is_env, is_lambda=is_lambda, is_wsgi=is_wsgi)
        if level > ENV_NONE:
            events[name] = [(-1, None, (), level)]
    return events, declared


def build_python_scopes(
    parsed: ParsedFile,
    module_bindings: dict[str, str],
    local_bindings: dict[int, dict[str, str]],
    *,
    has_os: bool,
) -> EnvScopes:
    scopes: EnvScopes = {}
    mod_events, mod_declared = EnvEvents(), set[str]()
    _record_body_assignments(
        PyBodyContext(parsed, parsed.root, module_bindings, has_os, mod_events, mod_declared, ({}, set()))
    )
    scopes[parsed.root.id] = (mod_events, mod_declared)
    for fn in sorted(parsed.nodes_of(*PYTHON_FUNCTION_KINDS), key=lambda f: f.start_byte):
        if fn.type == "function_definition" and function_name(fn).startswith("pytest_"):
            continue
        outer = _collect_scope_levels(parsed, fn, scopes)
        outer_bindings = bindings_at(fn, module_bindings, local_bindings)
        events, declared = _seed_fn_params(parsed, fn, outer_bindings, outer, has_os=has_os)
        body = fn.child_by_field_name("body")
        if body is not None and fn.type != "lambda":
            fn_bindings = bindings_at(body, module_bindings, local_bindings)
            nonlocals = outer_declared_names(parsed, body)
            _record_body_assignments(
                PyBodyContext(parsed, body, fn_bindings, has_os, events, declared, outer, nonlocals)
            )
        scopes[fn.id] = (events, declared)
    return scopes


def has_any_env_vars(scopes: EnvScopes) -> bool:
    return any(
        lvl > ENV_NONE for events, _ in scopes.values() for entries in events.values() for _, _, _, lvl in entries
    )


def env_state_at(parsed: ParsedFile, node: Node, scopes: EnvScopes) -> tuple[set[str], set[str], set[str]]:
    if is_in_pytest_hook(node):
        return set(), set(), set()
    levels, shadowed = _collect_scope_levels(parsed, node, scopes)
    proven = {var for var, lvl in levels.items() if lvl == ENV_PROVEN}
    return set(levels), proven, shadowed | set(levels)
