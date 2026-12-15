from dataclasses import dataclass

lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.scattered_settings.py_branches import (
    py_block_terminates,
    py_branch_info,
    py_branch_node,
    py_can_cap_branch,
    py_finally_has_jump,
    py_handler_block,
    py_try_body_clear_window,
    py_try_skips,
)
from pristine.checks.boundaries.data_flow.scattered_settings.python.annotations import (
    ENV_INFERRED,
    ENV_NONE,
    ENV_PROVEN,
)
from pristine.checks.boundaries.data_flow.scattered_settings.python.bindings import (
    PYTHON_FUNCTION_KINDS,
    binding_identifiers,
    block_shadowed_names,
    py_if_branch_partition,
    py_try_handler_partition,
)
from pristine.checks.boundaries.data_flow.scattered_settings.python.expressions import (
    assignment_target_and_rhs,
    is_env_source_expr,
    update_call_target_and_sources,
)
from pristine.checks.boundaries.data_flow.scattered_settings.timeline import (
    ExpiryRange,
    SkipRanges,
    TimelineEntry,
    branch_ends_cleared,
    cap_branch_entries,
    latest_entry_before,
)
from pristine.syntax.nodes import SyntaxNode
from pristine.syntax.parsing import ParsedFile
from pristine.syntax.python_scopes import ancestors

EXCEPT_KINDS = frozenset({"except_clause", "except_group_clause"})

EnvEvents = dict[str, list[TimelineEntry[int]]]


@dataclass(frozen=True)
class PyBodyContext:
    parsed: ParsedFile
    body: SyntaxNode
    bindings: dict[str, str]
    has_os: bool
    events: EnvEvents
    declared: set[str]
    outer: tuple[dict[str, int], set[str]]
    nonlocal_names: frozenset[str] = frozenset()

    def mark_local(self, name: str) -> None:
        if name not in self.nonlocal_names:
            self.declared.add(name)


def _branch_clears_or_terminates(events: EnvEvents, name: str, branch: Node | None) -> bool:
    if branch is None:
        return False
    return py_block_terminates(branch) or branch_ends_cleared(
        events.get(name, []), branch.start_byte, branch.end_byte, ENV_NONE
    )


def _exhaustive_if_parent(anc: Node, branch: Node, events: EnvEvents, name: str) -> tuple[Node, SkipRanges] | None:
    if (parts := py_if_branch_partition(anc, branch)) is None:
        return None
    if_stmt, prior, rest, skip_start = parts
    if all(_branch_clears_or_terminates(events, name, b) for b in prior) and all(py_block_terminates(b) for b in rest):
        return if_stmt, (() if skip_start is None else ((skip_start, if_stmt.end_byte),))
    return None


def _exhaustive_try_parent(anc: Node, events: EnvEvents, name: str) -> tuple[Node, SkipRanges] | None:
    try_stmt = anc if anc.type == "try_statement" else anc.parent
    if try_stmt is None or try_stmt.type != "try_statement" or py_finally_has_jump(try_stmt):
        return None
    handlers = [c for c in try_stmt.named_children if c.type in EXCEPT_KINDS]
    if anc.type == "try_statement":
        return (
            (try_stmt, py_try_skips(try_stmt))
            if all(py_block_terminates(py_handler_block(h)) for h in handlers)
            else None
        )
    if anc.type == "else_clause":
        ok = all(_branch_clears_or_terminates(events, name, py_handler_block(h)) for h in handlers)
        return (try_stmt, py_try_skips(try_stmt, include_except=False)) if ok else None
    if (parts := py_try_handler_partition(try_stmt, anc, handlers, py_handler_block)) is None:
        return None
    prior, rest, trailing = parts
    ok = all(_branch_clears_or_terminates(events, name, b) for b in prior) and all(py_block_terminates(b) for b in rest)
    return (try_stmt, trailing + py_try_skips(try_stmt, include_except=False)) if ok else None


def _is_exhaustive_branch(anc: Node, branch: Node, events: EnvEvents, name: str) -> tuple[Node, SkipRanges] | None:
    if anc.type in {"if_statement", "elif_clause"} or (
        anc.type == "else_clause" and anc.parent is not None and anc.parent.type == "if_statement"
    ):
        return _exhaustive_if_parent(anc, branch, events, name)
    if anc.type in {"try_statement", "else_clause"} or anc.type in EXCEPT_KINDS:
        return _exhaustive_try_parent(anc, events, name)
    return None


def _clear_window_and_cap(ctx: PyBodyContext, node: Node, name: str) -> tuple[ExpiryRange, SkipRanges, ExpiryRange]:
    current = node
    cap_range: ExpiryRange = None
    skips: list[tuple[int, int]] = []
    for anc in ancestors(node):
        if anc == ctx.body or anc.type in PYTHON_FUNCTION_KINDS:
            return None, tuple(skips), cap_range
        if (branch := py_branch_node(anc, current.start_byte)) is None:
            continue
        b_range = (branch.start_byte, branch.end_byte)
        if py_can_cap_branch(anc, branch, node.start_byte, ctx.body):
            cap_range = b_range
        if (promoted := _is_exhaustive_branch(anc, branch, ctx.events, name)) is not None:
            current, extra_skips = promoted
            skips.extend(extra_skips)
            continue
        if anc.type == "try_statement" and (win := py_try_body_clear_window(anc, current.start_byte)) is not None:
            return win[0], (*skips, *win[1]), cap_range
        return b_range, tuple(skips), cap_range
    return None, tuple(skips), cap_range


def record_py_clears(
    ctx: PyBodyContext, node: Node, names: set[str], start_byte: int, *, mark_declared: bool = True
) -> None:
    for bound in (n for n in names if n):
        if mark_declared:
            ctx.mark_local(bound)
        expiry, skips, cap_range = _clear_window_and_cap(ctx, node, bound)
        if bound in ctx.events:
            ctx.events[bound] = cap_branch_entries(ctx.events[bound], cap_range, before_byte=start_byte)
        ctx.events.setdefault(bound, []).append((start_byte, expiry, skips, ENV_NONE))


def _eval_rhs_in_scope(ctx: PyBodyContext, node: Node, right: Node) -> int:
    outer_levels, outer_shadowed = ctx.outer
    blocked = block_shadowed_names(ctx.parsed, node, stop_at_function=True)
    local_raw = {var: latest_entry_before(entries, right.end_byte, default=-1) for var, entries in ctx.events.items()}
    local_levels = {var: lvl for var, lvl in local_raw.items() if lvl > ENV_NONE}
    cleared = {var for var, lvl in local_raw.items() if lvl == ENV_NONE} | ctx.declared
    merged = {var: lvl for var, lvl in outer_levels.items() if var not in cleared} | local_levels
    levels = {var: lvl for var, lvl in merged.items() if var not in blocked}
    shadowed = outer_shadowed | blocked | cleared
    proven = {var for var, lvl in levels.items() if lvl == ENV_PROVEN}
    if is_env_source_expr(ctx.parsed, right, ctx.bindings, proven, has_os=ctx.has_os, shadowed=shadowed):
        return ENV_PROVEN
    if is_env_source_expr(ctx.parsed, right, ctx.bindings, set(levels), has_os=ctx.has_os, shadowed=shadowed):
        return ENV_INFERRED
    return ENV_NONE


def record_py_env_level(ctx: PyBodyContext, node: Node, name: str, level: int) -> None:
    term_exp, skips = py_branch_info(node, ctx.body)
    ctx.events.setdefault(name, []).append((node.end_byte, term_exp, skips, level))


def record_py_update_call(ctx: PyBodyContext, node: Node) -> None:
    name, sources = update_call_target_and_sources(ctx.parsed, node)
    if name is None or not sources:
        return
    level = max((_eval_rhs_in_scope(ctx, node, src) for src in sources), default=ENV_NONE)
    if level > ENV_NONE:
        record_py_env_level(ctx, node, name, level)


def record_py_assignment(ctx: PyBodyContext, node: Node) -> None:
    left, right, is_aug = assignment_target_and_rhs(ctx.parsed, node)
    if left is None:
        return
    if left.type != "identifier":
        if not is_aug:
            record_py_clears(ctx, node, binding_identifiers(ctx.parsed, left), node.end_byte)
        return
    if (name := ctx.parsed.text_of(left)) is None:
        return
    if right is None:
        ctx.mark_local(name)
        return
    level = _eval_rhs_in_scope(ctx, node, right)
    if is_aug and level == ENV_NONE:
        return
    ctx.mark_local(name)
    if level == ENV_NONE:
        record_py_clears(ctx, node, {name}, node.end_byte)
        return
    record_py_env_level(ctx, node, name, level)
