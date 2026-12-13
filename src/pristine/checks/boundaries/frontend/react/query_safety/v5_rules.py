from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.frontend import jsx_nodes as jn
from pristine.checks.boundaries.frontend.react.query_safety.scope import object_props
from pristine.reports.findings import Finding, Severity
from pristine.syntax import parsing as sp
from pristine.syntax.calls import has_unknown_argument
from pristine.syntax.nodes import FUNCTION_KINDS

DEPRECATED_QUERY_CALLBACKS = ("onSuccess", "onError", "onSettled")
FN_VALUE_KINDS = frozenset({"arrow_function", "function_expression", "method_definition"})
AWAIT_UNHANDLED_PARENTS = frozenset({"variable_declarator", "assignment_expression"})
REQUEST_CTORS = frozenset({"Request", "window.Request", "globalThis.Request"})
DOM_EVENT_PROPS = frozenset(
    {"onClick", "onDoubleClick", "onSubmit", "onChange", "onInput", "onFocus", "onBlur", "onKeyDown", "onKeyUp"}
    | {"onKeyPress", "onMouseDown", "onMouseUp", "onMouseEnter", "onMouseLeave", "onPointerDown", "onPointerUp"}
    | {"onTouchStart", "onTouchEnd", "onScroll", "onReset", "onContextMenu", "onDrag", "onDragStart", "onDragEnd"}
    | {"onDrop", "onPaste", "onCopy", "onCut", "onLoad", "onError", "onAnimationEnd", "onTransitionEnd", "onToggle"}
    | {"onClose", "onCancel", "onSelect", "onInvalid", "onWheel"}
)
FETCH_INIT_ARGS = 2
MIN_THEN_HANDLERS = 2
CALLBACK_FIX = (
    "onSuccess/onError/onSettled were removed from useQuery in TanStack Query v5; "
    "derive with select or handle in event/mutation callbacks"
)
VOID_QUERY_FN_MSG = "queryFn must return data (returning undefined throws in TanStack Query v5)"
MUTATE_ASYNC_MSG = "unhandled mutateAsync() rejects uncaught; wrap in try/catch or use mutate()"
SIGNAL_FIX = "pass the queryFn AbortSignal to fetch(..., { signal }) so cancelled queries abort in flight"


def _init_has_signal(parsed: sp.ParsedFile, init: Node) -> bool:
    if init.type != "object":
        return True
    opts, spread = object_props(parsed, init)
    sig = opts.get("signal")
    return spread or (sig is not None and parsed.text_of(sig) != "undefined")


def _request_has_signal(parsed: sp.ParsedFile, arg: Node) -> bool:
    ctor = jn.compact_of(parsed, arg.child_by_field_name("constructor")) if arg.type == "new_expression" else ""
    if ctor not in REQUEST_CTORS:
        return False
    req_args = [] if (a := arg.child_by_field_name("arguments")) is None else a.named_children
    return has_unknown_argument(req_args) or (
        len(req_args) >= FETCH_INIT_ARGS and _init_has_signal(parsed, req_args[1])
    )


def query_fetch_findings(parsed: sp.ParsedFile, fn_node: Node, check_id: str) -> Iterator[Finding]:
    for call in sp.typed_nodes(fn_node, "call_expression"):
        if jn.callee_text(parsed, call) not in jn.FETCH_CALLEES:
            continue
        args = [] if (a := call.child_by_field_name("arguments")) is None else a.named_children
        if has_unknown_argument(args):
            continue
        has_sig = (
            _init_has_signal(parsed, args[1])
            if len(args) >= FETCH_INIT_ARGS
            else bool(args) and _request_has_signal(parsed, args[0])
        )
        if not has_sig:
            yield Finding(
                parsed.path,
                sp.line_of(call),
                check_id,
                Severity.WARNING,
                f"fetch() in queryFn omits AbortSignal; {SIGNAL_FIX}",
            )


def deprecated_callback_findings(parsed: sp.ParsedFile, props: dict[str, Node], check_id: str) -> Iterator[Finding]:
    for name in DEPRECATED_QUERY_CALLBACKS:
        if (val := props.get(name)) is None:
            continue
        target = val.parent if val.parent is not None and val.parent.type == "pair" else val
        yield Finding(parsed.path, sp.line_of(target), check_id, Severity.ERROR, f"'{name}' is removed; {CALLBACK_FIX}")


def void_query_fn_finding(parsed: sp.ParsedFile, props: dict[str, Node], check_id: str) -> Finding | None:
    qfn = props.get("queryFn")
    if qfn is None or qfn.type not in FN_VALUE_KINDS:
        return None
    body = qfn.child_by_field_name("body")
    if body is None or body.type != "statement_block":
        return None
    has_return = any(
        node.type == "return_statement" and any(c.type != "comment" for c in node.named_children)
        for node in sp.owned_nodes(body, FUNCTION_KINDS)
    )
    return None if has_return else Finding(parsed.path, sp.line_of(qfn), check_id, Severity.ERROR, VOID_QUERY_FN_MSG)


def _chained_call(node: Node) -> tuple[Node, Node] | None:
    cur = node
    while cur.parent is not None and cur.parent.type == "parenthesized_expression":
        cur = cur.parent
    member = cur.parent
    if member is None or member.type != "member_expression" or member.child_by_field_name("object") != cur:
        return None
    call = member.parent
    if call is None or call.type != "call_expression" or call.child_by_field_name("function") != member:
        return None
    return member, call


def _handles_rejection(parsed: sp.ParsedFile, member: Node, next_call: Node) -> bool:
    prop = parsed.text_of(member.child_by_field_name("property"))
    if prop == "catch":
        return True
    if prop != "then":
        return False
    args = next_call.child_by_field_name("arguments")
    return args is not None and len(jn.non_comment_children(args)) >= MIN_THEN_HANDLERS


def _has_promise_catch(parsed: sp.ParsedFile, call: Node) -> tuple[bool, Node]:
    cur = call
    while (step := _chained_call(cur)) is not None:
        member, next_call = step
        if _handles_rejection(parsed, member, next_call):
            return True, next_call
        cur = next_call
    return False, cur


def _in_try_body(node: Node) -> bool:
    cur, holder = node, node.parent
    while holder is not None and holder.type not in FUNCTION_KINDS:
        if holder.type == "try_statement" and holder.child_by_field_name("body") == cur:
            return True
        cur, holder = holder, holder.parent
    return False


def _enclosing_function(node: Node) -> Node | None:
    cur = node.parent
    while cur is not None:
        if cur.type in FUNCTION_KINDS:
            return cur
        cur = cur.parent
    return None


def _is_dom_jsx_handler_fn(parsed: sp.ParsedFile, fn: Node) -> bool:
    cur = fn.parent
    while cur is not None and cur.type == "parenthesized_expression":
        cur = cur.parent
    if cur is None or cur.type != "jsx_expression" or cur.parent is None or cur.parent.type != "jsx_attribute":
        return False
    parts = jn.non_comment_children(cur.parent)
    name = jn.text_of(parts[0], parsed) if parts else ""
    return name.removesuffix("Capture") in DOM_EVENT_PROPS


def _is_async_fn(fn: Node) -> bool:
    return any(child.type == "async" for child in fn.children)


def _unwrap_mutate_async(parsed: sp.ParsedFile, top: Node) -> tuple[Node, bool, bool]:
    is_awaited, is_void = False, False
    while top.parent is not None:
        pt = top.parent.type
        if pt == "parenthesized_expression":
            top = top.parent
        elif pt == "await_expression":
            is_awaited, top = True, top.parent
        elif pt == "unary_expression" and parsed.text_of(top.parent.child_by_field_name("operator")) == "void":
            is_void, top = True, top.parent
        else:
            break
    return top, is_awaited, is_void


def unhandled_mutate_async_finding(parsed: sp.ParsedFile, call: Node, check_id: str) -> Finding | None:
    if _in_try_body(call):
        return None
    caught, top = _has_promise_catch(parsed, call)
    if caught:
        return None
    top, is_awaited, is_void = _unwrap_mutate_async(parsed, top)
    if (holder := top.parent) is None:
        return None
    enclosing = _enclosing_function(call)
    if enclosing is not None and _is_dom_jsx_handler_fn(parsed, enclosing):
        unhandled = (
            holder.type in {"expression_statement", "return_statement"}
            or (is_awaited and holder.type in AWAIT_UNHANDLED_PARENTS)
            or (holder == enclosing and holder.type == "arrow_function" and holder.child_by_field_name("body") == top)
        )
    elif (is_awaited and not is_void and enclosing is not None and _is_async_fn(enclosing)) or (
        holder.type == "return_statement"
    ):
        return None
    else:
        unhandled = holder.type == "expression_statement" or (is_awaited and holder.type in AWAIT_UNHANDLED_PARENTS)
    return Finding(parsed.path, sp.line_of(call), check_id, Severity.WARNING, MUTATE_ASYNC_MSG) if unhandled else None
