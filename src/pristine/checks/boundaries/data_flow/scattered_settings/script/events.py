from dataclasses import dataclass, field

lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.scattered_settings.js_branches import (
    js_body_terminates,
    js_branch_info,
    js_branch_node,
    js_can_cap_branch,
    js_closure_can_cap,
    js_finally_has_jump,
    js_try_skips,
)
from pristine.checks.boundaries.data_flow.scattered_settings.script.process_env import ENV_NONE
from pristine.checks.boundaries.data_flow.scattered_settings.script_sources import (
    first_non_comment_child,
    non_comment_children,
    unwrap_expr,
)
from pristine.checks.boundaries.data_flow.scattered_settings.timeline import (
    ExpiryRange,
    SkipRanges,
    TimelineEntry,
    branch_ends_cleared,
    cap_branch_entries,
)
from pristine.clients.script_calls import DECLARING_SCOPES, VAR_SCOPES
from pristine.syntax.parsing import ParsedFile
from pristine.syntax.python_scopes import ancestors

OBJECT_ASSIGN_MIN_ARGS = 2
ScopeEvents = dict[str, list[TimelineEntry[int]]]
ProcEvents = dict[str, list[TimelineEntry[bool]]]


def object_assign_target_and_sources(parsed: ParsedFile, call: Node) -> tuple[str | None, list[Node]]:
    callee = "".join((parsed.text_of(call.child_by_field_name("function")) or "").split()).replace("?.", ".")
    if callee != "Object.assign":
        return None, []
    args = call.child_by_field_name("arguments")
    items = non_comment_children(args) if args is not None else []
    if len(items) < OBJECT_ASSIGN_MIN_ARGS:
        return None, []
    target = unwrap_expr(items[0])
    if target is not None and target.type in {"assignment_expression", "augmented_assignment_expression"}:
        target = unwrap_expr(target.child_by_field_name("left"))
    if target is None or target.type != "identifier":
        return None, []
    sources = [(first_non_comment_child(s) if s.type == "spread_element" else s) for s in items[1:]]
    return parsed.text_of(target), [s for s in sources if s is not None]


def owner_scope(node: Node, *, is_var: bool) -> Node | None:
    targets = VAR_SCOPES if is_var else DECLARING_SCOPES
    return next((scope for scope in ancestors(node) if scope.type in targets), None)


def _branch_clears_or_terminates[T](entries: list[TimelineEntry[T]], branch: Node | None, cleared: T) -> bool:
    if branch is None:
        return False
    return js_body_terminates(branch) or branch_ends_cleared(entries, branch.start_byte, branch.end_byte, cleared)


def _exhaustive_if_parent[T](
    anc: Node, branch: Node, entries: list[TimelineEntry[T]], cleared: T
) -> tuple[Node, SkipRanges] | None:
    if anc.type == "if_statement":
        alt = anc.child_by_field_name("alternative")
        return (anc, ((branch.end_byte, anc.end_byte),)) if alt is not None and js_body_terminates(alt) else None
    if anc.parent is None or anc.parent.type != "if_statement":
        return None
    cons = anc.parent.child_by_field_name("consequence")
    return (anc.parent, ()) if _branch_clears_or_terminates(entries, cons, cleared) else None


def _exhaustive_parent[T](
    anc: Node, branch: Node, entries: list[TimelineEntry[T]], cleared: T
) -> tuple[Node, SkipRanges] | None:
    if anc.type in {"if_statement", "else_clause"}:
        return _exhaustive_if_parent(anc, branch, entries, cleared)
    if anc.type == "try_statement":
        handler = anc.child_by_field_name("handler")
        ok = not js_finally_has_jump(anc) and (
            handler is None or js_body_terminates(handler.child_by_field_name("body"))
        )
        return (anc, js_try_skips(anc)) if ok else None
    if anc.type == "catch_clause" and anc.parent is not None and anc.parent.type == "try_statement":
        try_body = anc.parent.child_by_field_name("body")
        ok = not js_finally_has_jump(anc.parent) and _branch_clears_or_terminates(entries, try_body, cleared)
        return (anc.parent, js_try_skips(anc.parent, include_handler=False)) if ok else None
    return None


def _clear_expiry_and_cap[T](
    node: Node, owner: Node, entries: list[TimelineEntry[T]], *, cleared: T
) -> tuple[ExpiryRange, SkipRanges, ExpiryRange]:
    current = node
    cap_range: ExpiryRange = None
    skips: list[tuple[int, int]] = []
    for anc in ancestors(node):
        if anc == owner:
            return None, tuple(skips), cap_range
        if anc.type in VAR_SCOPES:
            closure = (anc.start_byte, anc.end_byte)
            return closure, tuple(skips), (closure if js_closure_can_cap(node, anc) else None)
        if (branch := js_branch_node(anc, current.start_byte)) is None:
            continue
        b_range = (branch.start_byte, branch.end_byte)
        if js_can_cap_branch(anc, branch, node.start_byte, owner):
            cap_range = b_range
        if (promoted := _exhaustive_parent(anc, branch, entries, cleared)) is not None:
            current, extra_skips = promoted
            skips.extend(extra_skips)
            continue
        return b_range, tuple(skips), cap_range
    return None, tuple(skips), cap_range


@dataclass
class ScopeTimeline:
    events: ScopeEvents = field(default_factory=dict)
    procs: ProcEvents = field(default_factory=dict)
    declared: set[str] = field(default_factory=set)

    def _entry_for[T](
        self, track: dict[str, list[TimelineEntry[T]]], node: Node, owner: Node, name: str, *, cleared: T
    ) -> tuple[ExpiryRange, SkipRanges]:
        exp, skips, cap = _clear_expiry_and_cap(node, owner, track.get(name, []), cleared=cleared)
        if name in track:
            track[name] = cap_branch_entries(track[name], cap, before_byte=node.end_byte)
        return exp, skips

    def record(self, node: Node, owner: Node, name: str, *, start: int, level: int, is_proc: bool) -> None:
        branch_meta = js_branch_info(node, owner)
        lvl_exp, lvl_skips = (
            self._entry_for(self.events, node, owner, name, cleared=ENV_NONE) if level == ENV_NONE else branch_meta
        )
        proc_exp, proc_skips = branch_meta if is_proc else self._entry_for(self.procs, node, owner, name, cleared=False)
        self.events.setdefault(name, []).append((start, lvl_exp, lvl_skips, level))
        self.procs.setdefault(name, []).append((start, proc_exp, proc_skips, is_proc))


ScopeTable = dict[int, ScopeTimeline]


def _declaring_scope(node: Node, name: str, table: ScopeTable) -> tuple[Node, ScopeTimeline] | None:
    for scope in ancestors(node):
        if scope.type in DECLARING_SCOPES and (tl := table.get(scope.id)) is not None and name in tl.declared:
            return scope, tl
    return None


def record_loop_scoped_clear(node: Node, name: str, table: ScopeTable, start_byte: int, body: Node) -> None:
    if (found := _declaring_scope(node, name, table)) is None:
        return
    _, timeline = found
    expiry = (body.start_byte, body.end_byte)
    timeline.events.setdefault(name, []).append((start_byte, expiry, (), ENV_NONE))
    timeline.procs.setdefault(name, []).append((start_byte, expiry, (), False))


def append_to_declaring_scope(
    node: Node, name: str, table: ScopeTable, *, start_byte: int, level: int, is_proc: bool
) -> None:
    if (found := _declaring_scope(node, name, table)) is None:
        return
    scope, timeline = found
    timeline.record(node, scope, name, start=start_byte, level=level, is_proc=is_proc)


def has_any_env_vars(table: ScopeTable) -> bool:
    return any(
        lvl > ENV_NONE for tl in table.values() for entries in tl.events.values() for _, _, _, lvl in entries
    ) or any(is_proc for tl in table.values() for entries in tl.procs.values() for _, _, _, is_proc in entries)


def is_script_locally_shadowed(node: Node, name: str, table: ScopeTable) -> bool:
    return any(
        scope.type in DECLARING_SCOPES
        and scope.type != "program"
        and (tl := table.get(scope.id)) is not None
        and name in tl.declared
        for scope in ancestors(node)
    )
