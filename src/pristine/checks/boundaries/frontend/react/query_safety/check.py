from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.frontend import jsx_nodes as jn
from pristine.checks.boundaries.frontend.react.query_safety.scope import (
    IDENT_KINDS,
    bound_names,
    object_props,
    pattern_names,
    refs,
)
from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding, Severity
from pristine.syntax import parsing as sp
from pristine.syntax.calls import has_unknown_argument
from pristine.syntax.nodes import FUNCTION_KINDS

CHECK_ID = "SAFE-35"
FETCH_INIT_ARGS = 2
QUERY_CALLS = frozenset({"useQuery", "useSuspenseQuery", "useInfiniteQuery", "queryOptions"})
QUERY_FN_KINDS = frozenset({"function_declaration", "arrow_function", "function_expression", "method_definition"})
REQUEST_CTORS = frozenset({"Request", "window.Request", "globalThis.Request"})
FN_VALUE_KINDS = frozenset({"arrow_function", "function_expression", "method_definition"})
KEY_FIX = "include every local variable used in queryFn inside queryKey so the cache invalidates on change"
WATERFALL_FIX = "combine independent useSuspenseQuery calls into useSuspenseQueries to avoid serial waterfalls"
INVALIDATE_FIX = "pass a specific queryKey or predicate to invalidateQueries instead of clearing the entire cache"
SIGNAL_FIX = "pass the queryFn AbortSignal to fetch(..., { signal }) so cancelled queries abort in flight"


def _finding(path: str, node: Node, severity: Severity, message: str) -> Finding:
    return Finding(path, sp.line_of(node), CHECK_ID, severity, message)


def _first_object_props(parsed: sp.ParsedFile, call: Node) -> dict[str, Node] | None:
    args = call.child_by_field_name("arguments")
    first = args.named_child(0) if args is not None and args.named_child_count else None
    return object_props(parsed, first)[0] if first is not None and first.type == "object" else None


def _fn_local_patterns(fn_node: Node) -> Iterator[Node | None]:
    for c in sp.subtree_nodes(fn_node):
        if c.type in {"variable_declarator", "function_declaration"}:
            yield c.child_by_field_name("name")
        elif c.type in FUNCTION_KINDS:
            yield from (c.child_by_field_name("parameter"), c.child_by_field_name("parameters"))
        elif c.type == "catch_clause":
            yield c.child_by_field_name("parameter")


def _missing_key(parsed: sp.ParsedFile, call: Node, props: dict[str, Node], scoped: set[str]) -> Finding | None:
    key_node, fn_node = props.get("queryKey"), props.get("queryFn")
    if key_node is None or fn_node is None or fn_node.type not in FN_VALUE_KINDS or key_node.type in IDENT_KINDS:
        return None
    excluded = pattern_names(parsed, *_fn_local_patterns(fn_node))
    used = {
        n for n in refs(parsed, fn_node, skip_callees=True) if n in scoped and n not in excluded and not n[0].isupper()
    }
    if not (missing := sorted(used - refs(parsed, key_node))):
        return None
    return _finding(
        parsed.path, call, Severity.ERROR, f"queryFn uses {', '.join(missing)} missing from queryKey; {KEY_FIX}"
    )


def _record_decl(
    parsed: sp.ParsedFile, node: Node, decls: list[tuple[int, set[str]]], prior: set[str], *, track_prior: bool
) -> None:
    val, names = node.child_by_field_name("value"), pattern_names(parsed, node.child_by_field_name("name"))
    if val is None or val.type not in FN_VALUE_KINDS:
        decls.append((node.end_byte, names))
    if track_prior and val is not None and not prior.isdisjoint(refs(parsed, val)):
        prior.update(names)


def _fn_findings(parsed: sp.ParsedFile, fn: Node, body: Node, *, has_suspense: bool) -> Iterator[Finding]:
    if body.type in FUNCTION_KINDS:
        return
    check_wf = has_suspense and jn.scope_role(parsed, fn, require_jsx_for_named=False)[0] is not None
    params = pattern_names(parsed, fn.child_by_field_name("parameter"), fn.child_by_field_name("parameters"))
    decls, prior, seen = list[tuple[int, set[str]]](), set[str](), 0
    for node in (body, *sp.owned_nodes(body, FUNCTION_KINDS)):
        if node.type == "variable_declarator":
            _record_decl(parsed, node, decls, prior, track_prior=check_wf and seen > 0)
        if (
            node.type != "call_expression"
            or (tail := jn.callee_text(parsed, node).rsplit(".", 1)[-1]) not in QUERY_CALLS
        ):
            continue
        scoped = params.union(*(names for end_byte, names in decls if end_byte < node.start_byte))
        if (props := _first_object_props(parsed, node)) is not None and (
            f := _missing_key(parsed, node, props, scoped)
        ):
            yield f
        if not check_wf or tail != "useSuspenseQuery":
            continue
        args = node.child_by_field_name("arguments")
        if seen > 0 and prior.isdisjoint(set() if args is None else refs(parsed, args)):
            yield _finding(parsed.path, node, Severity.WARNING, f"independent serial useSuspenseQuery; {WATERFALL_FIX}")
        seen += 1
        prior.update(bound_names(parsed, node))


def _is_broad_query_key(parsed: sp.ParsedFile, props: dict[str, Node]) -> bool:
    if (key_val := props.get("queryKey")) is None or parsed.text_of(key_val) == "undefined":
        return True
    if key_val.type == "array" and not jn.non_comment_children(key_val):
        return (exact := props.get("exact")) is None or exact.type != "true"
    return False


def _invalidate_finding(parsed: sp.ParsedFile, call: Node) -> Finding | None:
    arg_list = [] if (a := call.child_by_field_name("arguments")) is None else a.named_children
    if not arg_list:
        return _finding(
            parsed.path, call, Severity.ERROR, f"invalidateQueries() called without filters; {INVALIDATE_FIX}"
        )
    props, spread = object_props(parsed, arg_list[0]) if arg_list[0].type == "object" else ({}, True)
    has_pred = (pred := props.get("predicate")) is not None and parsed.text_of(pred) != "undefined"
    if spread or has_pred or not _is_broad_query_key(parsed, props):
        return None
    return _finding(
        parsed.path, call, Severity.ERROR, f"invalidateQueries() lacks queryKey or predicate; {INVALIDATE_FIX}"
    )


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


def _query_fetch_findings(parsed: sp.ParsedFile, fn_node: Node) -> Iterator[Finding]:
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
            yield _finding(parsed.path, call, Severity.WARNING, f"fetch() in queryFn omits AbortSignal; {SIGNAL_FIX}")


def check_query_safety(parsed: sp.ParsedFile) -> list[Finding]:
    if not jn.is_eligible(parsed, jn.SCRIPT_LANGUAGES_SET, skip_tests=True):
        return []
    text = parsed.text
    has_query, has_inv = any(token in text for token in QUERY_CALLS), "invalidateQueries" in text
    if not has_query and not has_inv:
        return []
    has_fetch, has_suspense = "fetch" in text, "useSuspenseQuery" in text
    findings, fns_with_queries = list[Finding](), dict[int, Node]()
    for call in parsed.nodes_of("call_expression"):
        callee = jn.callee_text(parsed, call)
        if has_inv and callee.endswith(".invalidateQueries") and (inv := _invalidate_finding(parsed, call)) is not None:
            findings.append(inv)
        if not has_query or (tail := callee.rsplit(".", 1)[-1]) not in QUERY_CALLS:
            continue
        if (fn := jn.enclosing_body_function(call)) is not None and fn.type in QUERY_FN_KINDS:
            fns_with_queries[fn.id] = fn
        if (
            has_fetch
            and tail != "useSuspenseQuery"
            and (props := _first_object_props(parsed, call)) is not None
            and (qfn := props.get("queryFn")) is not None
        ):
            findings.extend(_query_fetch_findings(parsed, qfn))
    for fn in sorted(fns_with_queries.values(), key=lambda node: (node.start_byte, -node.end_byte)):
        if (body := fn.child_by_field_name("body")) is not None:
            findings.extend(_fn_findings(parsed, fn, body, has_suspense=has_suspense))
    return findings


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="TanStack Query Keys, Cancellation, and Waterfalls",
    summary=(
        "TanStack Query checks in JS/TS/JSX/TSX: local values referenced in queryFn but missing from queryKey, "
        "independent serial useSuspenseQuery waterfalls, broad invalidateQueries() calls lacking queryKey or "
        "predicate, and fetch() calls inside queryFn omitting AbortSignal. Tests and .d.ts are exempt."
    ),
    run=check_query_safety,
)
