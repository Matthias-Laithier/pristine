lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.scattered_settings.timeline import ExpiryRange, SkipRanges
from pristine.checks.boundaries.data_flow.scattered_settings.try_flow import (
    EARLY_EXIT_KINDS,
    enclosing_try_clause_end,
    has_prior_jump,
    terminating_expiry_and_skips,
)
from pristine.syntax.python_scopes import ancestors, own_nodes

PY_FN_KINDS = frozenset({"function_definition", "lambda"})
PY_SCOPE_KINDS = PY_FN_KINDS | {"module"}
PY_LOOP_KINDS = frozenset({"for_statement", "while_statement"})
PY_JUMP_STOPS = PY_FN_KINDS | {"class_definition"} | PY_LOOP_KINDS
PY_WHOLE_BRANCHES = PY_LOOP_KINDS | {"else_clause", "except_clause", "except_group_clause", "case_clause"}
PY_TERMINATING = frozenset({"return_statement", "raise_statement"})
PY_EXCEPT_KINDS = frozenset({"except_clause", "except_group_clause"})
PY_TERNARY_PARTS = 3


def _py_if_terminates(if_stmt: Node) -> bool:
    else_clause = next((c for c in if_stmt.named_children if c.type == "else_clause"), None)
    if else_clause is None:
        return False
    bodies = [
        if_stmt.child_by_field_name("consequence"),
        *(c.child_by_field_name("consequence") for c in if_stmt.named_children if c.type == "elif_clause"),
        else_clause.child_by_field_name("body"),
    ]
    return all(py_block_terminates(b) for b in bodies)


def _py_try_terminates(try_stmt: Node) -> bool:
    fin = next((c for c in try_stmt.named_children if c.type == "finally_clause"), None)
    if fin is not None:
        if py_block_terminates(py_handler_block(fin)):
            return True
        if any(own_nodes(fin, PY_JUMP_STOPS, kinds=EARLY_EXIT_KINDS)):
            return False
    else_clause = next((c for c in try_stmt.named_children if c.type == "else_clause"), None)
    normal_ok = py_block_terminates(try_stmt.child_by_field_name("body")) or (
        else_clause is not None and py_block_terminates(else_clause.child_by_field_name("body"))
    )
    handlers = [c for c in try_stmt.named_children if c.type in PY_EXCEPT_KINDS]
    return normal_ok and all(py_block_terminates(py_handler_block(h)) for h in handlers)


def py_block_terminates(block: Node | None) -> bool:
    if block is None or any(own_nodes(block, PY_JUMP_STOPS, kinds=EARLY_EXIT_KINDS)):
        return False
    last = next((c for c in reversed(block.named_children) if c.type != "comment"), None)
    if last is None:
        return False
    if last.type == "if_statement":
        return _py_if_terminates(last)
    if last.type == "try_statement":
        return _py_try_terminates(last)
    return last.type in PY_TERMINATING


def _py_expr_branch(anc: Node, byte: int) -> Node | None:
    if anc.type == "boolean_operator":
        right = anc.child_by_field_name("right")
        return right if right is not None and right.start_byte <= byte <= right.end_byte else None
    parts = [c for c in anc.named_children if c.type != "comment"]
    if anc.type != "conditional_expression" or len(parts) < PY_TERNARY_PARTS:
        return None
    return next((arm for arm in (parts[0], parts[2]) if arm.start_byte <= byte <= arm.end_byte), None)


def py_branch_node(anc: Node, byte: int) -> Node | None:
    if anc.type in PY_WHOLE_BRANCHES:
        body = anc.child_by_field_name("body") or anc.child_by_field_name("consequence")
        target = body if body is not None else next((c for c in anc.named_children if c.type == "block"), anc)
        return target if target.start_byte <= byte <= target.end_byte else None
    if anc.type in {"boolean_operator", "conditional_expression"}:
        return _py_expr_branch(anc, byte)
    if anc.type not in {"if_statement", "elif_clause", "try_statement"}:
        return None
    body = anc.child_by_field_name("body" if anc.type == "try_statement" else "consequence")
    return body if body is not None and body.start_byte <= byte <= body.end_byte else None


def py_handler_block(clause: Node) -> Node | None:
    return next((c for c in clause.named_children if c.type == "block"), None)


def py_try_skips(try_stmt: Node, *, include_except: bool = True) -> SkipRanges:
    skip_kinds = PY_EXCEPT_KINDS | {"finally_clause"} if include_except else {"finally_clause"}
    return tuple((c.start_byte, c.end_byte) for c in try_stmt.named_children if c.type in skip_kinds)


def py_can_cap_branch(anc: Node, branch: Node, clear_byte: int, scope_body: Node) -> bool:
    return (
        anc.type != "try_statement"
        and enclosing_try_clause_end(branch, scope_body, PY_SCOPE_KINDS, finally_kind="finally_clause") is None
        and not has_prior_jump(branch, clear_byte, PY_JUMP_STOPS, EARLY_EXIT_KINDS)
    )


def py_try_body_clear_window(anc: Node, byte: int) -> tuple[tuple[int, int], SkipRanges] | None:
    body = anc.child_by_field_name("body")
    if body is None or not (body.start_byte <= byte <= body.end_byte):
        return None
    else_clause = next((c for c in anc.named_children if c.type == "else_clause"), None)
    if else_clause is not None and body.end_byte < else_clause.start_byte:
        return (body.start_byte, else_clause.end_byte), ((body.end_byte, else_clause.start_byte),)
    return (body.start_byte, body.end_byte), ()


def _py_try_sibling_skip(anc: Node) -> tuple[int, int] | None:
    parent = anc.parent
    if parent is None:
        return None
    if anc.type == "except_clause":
        fin = next((c for c in parent.named_children if c.type == "finally_clause"), None)
        hi = fin.start_byte if fin is not None else parent.end_byte
        return (anc.end_byte, hi) if anc.end_byte < hi else None
    else_clause = next((c for c in parent.named_children if c.type == "else_clause"), None)
    return (else_clause.start_byte, else_clause.end_byte) if else_clause is not None else None


def _py_sibling_skip_window(anc: Node, byte: int) -> tuple[int, int] | None:
    if anc.type == "if_statement":
        body = anc.child_by_field_name("consequence")
        if body is not None and body.start_byte <= byte <= body.end_byte < anc.end_byte:
            return body.end_byte, anc.end_byte
    if anc.type == "elif_clause" and anc.parent is not None and anc.end_byte < anc.parent.end_byte:
        return anc.end_byte, anc.parent.end_byte
    if anc.type in PY_EXCEPT_KINDS:
        return _py_try_sibling_skip(anc)
    if anc.type == "conditional_expression":
        parts = [c for c in anc.named_children if c.type != "comment"]
        if len(parts) >= PY_TERNARY_PARTS and parts[0].start_byte <= byte <= parts[0].end_byte < anc.end_byte:
            return parts[0].end_byte, anc.end_byte
    if anc.type == "case_clause" and anc.parent is not None and anc.parent.parent is not None:
        match_stmt = anc.parent.parent
        if anc.end_byte < match_stmt.end_byte:
            return anc.end_byte, match_stmt.end_byte
    return None


def _py_try_handlers_terminate(try_stmt: Node) -> bool:
    handlers = [c for c in try_stmt.named_children if c.type in PY_EXCEPT_KINDS]
    return all(py_block_terminates(py_handler_block(h)) for h in handlers)


def py_finally_has_jump(try_stmt: Node) -> bool:
    fin = next((c for c in try_stmt.named_children if c.type == "finally_clause"), None)
    return fin is not None and any(own_nodes(fin, PY_JUMP_STOPS, kinds=EARLY_EXIT_KINDS))


def _py_terminating_step(branch: Node | None, scope_body: Node) -> tuple[ExpiryRange, SkipRanges]:
    if branch is None or not py_block_terminates(branch):
        return None, ()
    return terminating_expiry_and_skips(
        branch,
        scope_body,
        PY_SCOPE_KINDS,
        handlers_terminate=_py_try_handlers_terminate,
        finally_has_jump=py_finally_has_jump,
    )


def py_branch_info(node: Node, scope_body: Node) -> tuple[ExpiryRange, SkipRanges]:
    skips: list[tuple[int, int]] = []
    for anc in ancestors(node):
        if anc == scope_body or anc.type in PY_SCOPE_KINDS:
            break
        branch = py_branch_node(anc, node.start_byte)
        expiry, extra = _py_terminating_step(branch, scope_body)
        skips.extend(extra)
        if expiry is not None:
            return expiry, tuple(skips)
        if (window := _py_sibling_skip_window(anc, node.start_byte)) is not None:
            skips.append(window)
    return None, tuple(skips)
