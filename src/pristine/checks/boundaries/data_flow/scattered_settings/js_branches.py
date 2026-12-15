lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.scattered_settings.timeline import ExpiryRange, SkipRanges
from pristine.checks.boundaries.data_flow.scattered_settings.try_flow import (
    enclosing_try_clause_end,
    terminating_expiry_and_skips,
)
from pristine.clients.script_calls import VAR_SCOPES
from pristine.syntax.nodes import FUNCTION_KINDS
from pristine.syntax.python_scopes import ancestors, own_nodes

SCRIPT_COMMENT_KINDS = frozenset({"comment", "line_comment", "block_comment"})
JS_LOOP_KINDS = frozenset({"while_statement", "do_statement", "for_statement", "for_in_statement"})
JS_BODY_BRANCHES = JS_LOOP_KINDS | {"catch_clause"}
JS_LOOP_STOPS = VAR_SCOPES | JS_LOOP_KINDS
JS_BREAK_STOPS = JS_LOOP_STOPS | {"switch_statement"}
JS_SWITCH_ARMS = frozenset({"switch_case", "switch_default"})
JS_TERMINATING = frozenset({"return_statement", "throw_statement"})
BREAK_KIND = frozenset({"break_statement"})
CONTINUE_KIND = frozenset({"continue_statement"})
JS_SHORT_CIRCUIT_OPS = frozenset({"&&", "||", "??"})


def _js_first_non_comment(node: Node) -> Node | None:
    return next((c for c in node.named_children if c.type not in SCRIPT_COMMENT_KINDS), None)


def _js_last_non_comment(node: Node) -> Node | None:
    return next((c for c in reversed(node.named_children) if c.type not in SCRIPT_COMMENT_KINDS), None)


def _js_has_uncaptured_jump(node: Node, before_byte: int | None = None, *, ignore_break: bool = False) -> bool:
    if not ignore_break and any(
        before_byte is None or j.start_byte < before_byte for j in own_nodes(node, JS_BREAK_STOPS, kinds=BREAK_KIND)
    ):
        return True
    return any(
        before_byte is None or j.start_byte < before_byte for j in own_nodes(node, JS_LOOP_STOPS, kinds=CONTINUE_KIND)
    )


def _in_nested_closure(node: Node, owner: Node) -> bool:
    for anc in ancestors(node):
        if anc == owner:
            return False
        if anc.type in VAR_SCOPES:
            return True
    return False


def _js_try_exits(try_stmt: Node, *, allow_break: bool) -> bool:
    fin = try_stmt.child_by_field_name("finalizer")
    if fin is not None:
        if _js_exits(fin.child_by_field_name("body") or _js_first_non_comment(fin), allow_break=allow_break):
            return True
        if _js_has_uncaptured_jump(fin, ignore_break=allow_break):
            return False
    handler = try_stmt.child_by_field_name("handler")
    body_ok = _js_exits(try_stmt.child_by_field_name("body"), allow_break=allow_break)
    return body_ok and (handler is None or _js_exits(handler.child_by_field_name("body"), allow_break=allow_break))


def _js_exits(body: Node | None, *, allow_break: bool) -> bool:
    if body is None:
        return False
    if body.type in JS_TERMINATING or (allow_break and body.type == "break_statement"):
        return True
    if body.type == "else_clause":
        return _js_exits(_js_first_non_comment(body), allow_break=allow_break)
    if body.type == "if_statement":
        alt = body.child_by_field_name("alternative")
        return (
            alt is not None
            and _js_exits(body.child_by_field_name("consequence"), allow_break=allow_break)
            and _js_exits(alt, allow_break=allow_break)
        )
    if body.type == "try_statement":
        return _js_try_exits(body, allow_break=allow_break)
    return (
        body.type in {"statement_block", "switch_case", "switch_default"}
        and bool(body.named_child_count)
        and (allow_break or not _js_has_uncaptured_jump(body))
        and _js_exits(_js_last_non_comment(body), allow_break=allow_break)
    )


def js_body_terminates(body: Node | None) -> bool:
    return _js_exits(body, allow_break=False)


def _js_expr_branch(anc: Node, byte: int) -> Node | None:
    if anc.type == "binary_expression":
        op = anc.child_by_field_name("operator")
        right = anc.child_by_field_name("right")
        in_right = right is not None and right.start_byte <= byte <= right.end_byte
        return right if op is not None and op.type in JS_SHORT_CIRCUIT_OPS and in_right else None
    for field in ("consequence", "alternative"):
        arm = anc.child_by_field_name(field)
        if arm is not None and arm.start_byte <= byte <= arm.end_byte:
            return arm
    return None


def js_branch_node(anc: Node, byte: int) -> Node | None:
    if anc.type == "else_clause":
        return _js_first_non_comment(anc) or anc
    if anc.type in JS_SWITCH_ARMS:
        return anc
    if anc.type in {"binary_expression", "ternary_expression"}:
        return _js_expr_branch(anc, byte)
    if anc.type in JS_BODY_BRANCHES or anc.type in {"if_statement", "try_statement"}:
        body = anc.child_by_field_name("consequence" if anc.type == "if_statement" else "body")
        if body is not None and body.start_byte <= byte <= body.end_byte:
            return body
        inc = anc.child_by_field_name("increment") if anc.type == "for_statement" else None
        return inc if inc is not None and inc.start_byte <= byte <= inc.end_byte else None
    return None


def js_try_skips(anc: Node, *, include_handler: bool = True) -> SkipRanges:
    fields = ("handler", "finalizer") if include_handler else ("finalizer",)
    return tuple((c.start_byte, c.end_byte) for f in fields if (c := anc.child_by_field_name(f)) is not None)


def js_can_cap_branch(anc: Node, branch: Node, clear_byte: int, owner: Node) -> bool:
    return (
        anc.type != "try_statement"
        and enclosing_try_clause_end(branch, owner, VAR_SCOPES, finally_kind="finally_clause") is None
        and not _js_has_uncaptured_jump(branch, before_byte=clear_byte)
    )


def js_closure_can_cap(node: Node, closure: Node) -> bool:
    return enclosing_try_clause_end(node, closure, VAR_SCOPES, finally_kind="finally_clause") is None and not any(
        own_nodes(closure, VAR_SCOPES, kinds=JS_TERMINATING)
    )


def _js_sibling_skip(anc: Node, branch: Node | None) -> tuple[int, int] | None:
    if anc.type in {"if_statement", "ternary_expression"} and branch is not None:
        cons = anc.child_by_field_name("consequence")
        if branch == cons and branch.end_byte < anc.end_byte:
            return branch.end_byte, anc.end_byte
    if (
        anc.type in JS_SWITCH_ARMS
        and anc.parent is not None
        and anc.end_byte < anc.parent.end_byte
        and _js_exits(anc, allow_break=True)
    ):
        return anc.end_byte, anc.parent.end_byte
    return None


def _js_try_handlers_terminate(try_stmt: Node) -> bool:
    handler = try_stmt.child_by_field_name("handler")
    return handler is None or js_body_terminates(handler.child_by_field_name("body"))


def js_finally_has_jump(try_stmt: Node) -> bool:
    fin = try_stmt.child_by_field_name("finalizer")
    return fin is not None and _js_has_uncaptured_jump(fin)


def _js_terminating_step(branch: Node | None, owner: Node, *, in_closure: bool) -> tuple[ExpiryRange, SkipRanges]:
    if in_closure or branch is None or not js_body_terminates(branch):
        return None, ()
    return terminating_expiry_and_skips(
        branch,
        owner,
        VAR_SCOPES,
        handlers_terminate=_js_try_handlers_terminate,
        finally_has_jump=js_finally_has_jump,
    )


def script_event_order(node: Node) -> tuple[int, int]:
    if node.type in FUNCTION_KINDS:
        return node.start_byte, -node.end_byte
    if node.type == "for_in_statement":
        body = node.child_by_field_name("body")
        return (body.start_byte if body is not None else node.start_byte), -node.end_byte
    return node.end_byte, -node.start_byte


def js_branch_info(node: Node, owner: Node) -> tuple[ExpiryRange, SkipRanges]:
    skips: list[tuple[int, int]] = []
    in_closure = _in_nested_closure(node, owner)
    for anc in ancestors(node):
        if anc == owner or anc.type in VAR_SCOPES:
            break
        branch = js_branch_node(anc, node.start_byte)
        expiry, extra = _js_terminating_step(branch, owner, in_closure=in_closure)
        skips.extend(extra)
        if expiry is not None:
            return expiry, tuple(skips)
        if (window := _js_sibling_skip(anc, branch)) is not None:
            skips.append(window)
    return None, tuple(skips)
