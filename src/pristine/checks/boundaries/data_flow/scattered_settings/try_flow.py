from collections.abc import Callable

lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.scattered_settings.timeline import ExpiryRange, SkipRanges
from pristine.syntax.python_scopes import ancestors, own_nodes

EARLY_EXIT_KINDS = frozenset({"break_statement", "continue_statement"})


def enclosing_try_clause_end(node: Node, owner: Node, scope_stops: frozenset[str], *, finally_kind: str) -> int | None:
    for anc in ancestors(node):
        if anc == owner or anc.type in scope_stops:
            return None
        if anc.type != "try_statement":
            continue
        body = anc.child_by_field_name("body")
        if body is not None and body.start_byte <= node.start_byte <= body.end_byte:
            return body.end_byte
        fin = next((c for c in anc.named_children if c.type == finally_kind), None)
        if fin is not None and node.start_byte < fin.start_byte:
            return fin.start_byte
    return None


def has_prior_jump(branch: Node, clear_byte: int, stops: frozenset[str], kinds: frozenset[str]) -> bool:
    return any(j.start_byte < clear_byte for j in own_nodes(branch, stops, kinds=kinds))


def _try_post_clause_step(
    try_stmt: Node, branch_start: int, *, handlers_terminate: Callable[[Node], bool]
) -> tuple[int | None, bool, tuple[int, int] | None]:
    body = try_stmt.child_by_field_name("body")
    if body is not None and body.start_byte <= branch_start <= body.end_byte:
        else_clause = next((c for c in try_stmt.named_children if c.type == "else_clause"), None)
        else_skip = (else_clause.start_byte, else_clause.end_byte) if else_clause is not None else None
        return body.end_byte, handlers_terminate(try_stmt), else_skip
    fin = next((c for c in try_stmt.named_children if c.type == "finally_clause"), None)
    if fin is not None and branch_start < fin.start_byte:
        return fin.start_byte, True, None
    return None, True, None


def terminating_expiry_and_skips(
    branch: Node,
    owner: Node,
    scope_stops: frozenset[str],
    *,
    handlers_terminate: Callable[[Node], bool],
    finally_has_jump: Callable[[Node], bool],
) -> tuple[ExpiryRange, SkipRanges]:
    skips: list[tuple[int, int]] = []
    skip_from, outer_end, unbounded = branch.end_byte, branch.end_byte, False
    for anc in ancestors(branch):
        if anc == owner or anc.type in scope_stops:
            break
        if anc.type != "try_statement":
            continue
        clause_end, bounded, else_skip = _try_post_clause_step(
            anc, branch.start_byte, handlers_terminate=handlers_terminate
        )
        if clause_end is None:
            continue
        if skip_from < clause_end:
            skips.append((skip_from, clause_end))
        if else_skip is not None:
            skips.append(else_skip)
        skip_from, outer_end = anc.end_byte, anc.end_byte
        if not bounded or finally_has_jump(anc):
            unbounded = True
            break
    return (None if unbounded else (branch.start_byte, outer_end)), tuple(skips)
