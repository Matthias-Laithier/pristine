from collections.abc import Iterator
from pathlib import PurePath

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.files.path_roles import is_test_path
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax import parsing as sp
from pristine.syntax.calls import callee_of, has_unknown_argument
from pristine.syntax.nodes import FUNCTION_KINDS

CHECK_ID = "SAFE-35"
DECLARATION_SUFFIXES = (".d.ts", ".d.mts", ".d.cts")
HOOK_PREFIX_LEN = 3
FETCH_INIT_ARGS = 2
QUERY_CALLS = frozenset({"useQuery", "useSuspenseQuery", "useInfiniteQuery", "queryOptions"})
FETCH_CALLEES = frozenset({"fetch", "window.fetch", "globalThis.fetch"})
FN_VALUE_KINDS = frozenset({"arrow_function", "function_expression", "method_definition"})
PROP_KINDS = frozenset({"pair", "shorthand_property_identifier", "method_definition"})
IDENT_KINDS = frozenset({"identifier", "shorthand_property_identifier"})
BOUND_WRAPPERS = frozenset({"parenthesized_expression", "member_expression", "non_null_expression", "as_expression"})
PATTERN_CONTAINERS = frozenset(
    {"rest_pattern", "rest_parameter", "object_pattern", "array_pattern", "formal_parameters"}
)
PATTERN_FIELDS = {"required_parameter": "pattern", "optional_parameter": "pattern", "pair_pattern": "value"} | {
    "assignment_pattern": "left",
    "object_assignment_pattern": "left",
}
REQUIRED_TEXT = dict.fromkeys(
    SCRIPT_LANGUAGES, ("useQuery", "useSuspenseQuery", "useInfiniteQuery", "queryOptions", "invalidateQueries")
)
KEY_FIX = "include every local variable used in queryFn inside queryKey so the cache invalidates on change"
WATERFALL_FIX = "combine independent useSuspenseQuery calls into useSuspenseQueries to avoid serial waterfalls"
INVALIDATE_FIX = "pass a specific queryKey or predicate to invalidateQueries instead of clearing the entire cache"
SIGNAL_FIX = "pass the queryFn AbortSignal to fetch(..., { signal }) so cancelled queries abort in flight"


def _finding(path: str, node: Node, severity: Severity, message: str) -> Finding:
    return Finding(path, sp.line_of(node), CHECK_ID, severity, message)


def _object_props(obj: Node) -> tuple[dict[str, Node], bool]:
    props: dict[str, Node] = {}
    for child in obj.named_children:
        key_node = child.child_by_field_name("key") or child.child_by_field_name("name") or child
        val = child.child_by_field_name("value") if child.type == "pair" else child
        if child.type in PROP_KINDS and (key := sp.node_text(key_node)) is not None and val is not None:
            props[key] = val
    return props, any(child.type == "spread_element" for child in obj.named_children)


def _pattern_names(*roots: Node | None) -> set[str]:
    names: set[str] = set()
    pending = [root for root in roots if root is not None]
    while pending:
        curr = pending.pop()
        if curr.type in {"identifier", "shorthand_property_identifier_pattern"}:
            names.add(sp.node_text(curr) or "")
        elif (field := PATTERN_FIELDS.get(curr.type)) is not None:
            pending.extend(filter(None, (curr.child_by_field_name(field),)))
        elif curr.type in PATTERN_CONTAINERS:
            pending.extend(curr.named_children)
    names.discard("")
    return names


def _refs(node: Node, *, skip_callees: bool = False) -> set[str]:
    names: set[str] = set()
    for c in sp.subtree_nodes(node):
        p = c.parent
        is_call = p is not None and p.type == "call_expression" and p.child_by_field_name("function") == c
        if c.type in IDENT_KINDS and (not skip_callees or not is_call) and (name := sp.node_text(c)) is not None:
            names.add(name)
    return names


def _query_props(call: Node) -> dict[str, Node] | None:
    if callee_of(call).rsplit(".", 1)[-1] not in QUERY_CALLS:
        return None
    args = call.child_by_field_name("arguments")
    if args is None or not args.named_children or args.named_children[0].type != "object":
        return None
    return _object_props(args.named_children[0])[0]


def _missing_key(path: str, call: Node, props: dict[str, Node], scoped: set[str]) -> Finding | None:
    key_node, fn_node = props.get("queryKey"), props.get("queryFn")
    if key_node is None or fn_node is None or fn_node.type not in FN_VALUE_KINDS or key_node.type in IDENT_KINDS:
        return None
    decl_kinds = {"variable_declarator", "function_declaration"}
    fn_decls = [c.child_by_field_name("name") for c in sp.subtree_nodes(fn_node) if c.type in decl_kinds]
    excluded = _pattern_names(
        fn_node.child_by_field_name("parameter"), fn_node.child_by_field_name("parameters"), *fn_decls
    )
    used = {n for n in _refs(fn_node, skip_callees=True) if n in scoped and n not in excluded and not n[0].isupper()}
    if not (missing := sorted(used - _refs(key_node))):
        return None
    return _finding(path, call, Severity.ERROR, f"queryFn uses {', '.join(missing)} missing from queryKey; {KEY_FIX}")


def _bound_names(call: Node) -> set[str]:
    holder = call.parent
    while holder is not None and holder.type in BOUND_WRAPPERS:
        holder = holder.parent
    if holder is not None and holder.type == "variable_declarator":
        return _pattern_names(holder.child_by_field_name("name"))
    return set()


def _is_component_or_hook(node: Node) -> bool:
    name = sp.script_function_name(node) or ""
    if name:
        is_hook = len(name) > HOOK_PREFIX_LEN and name.startswith("use") and name[HOOK_PREFIX_LEN].isupper()
        return is_hook or (name[0].isupper() and any(ch.islower() for ch in name))
    return node.parent is not None and node.parent.type == "export_statement" and sp.returns_jsx(node)


def _record_decl(node: Node, decls: list[tuple[int, set[str]]], prior: set[str], *, track_prior: bool) -> None:
    val, names = node.child_by_field_name("value"), _pattern_names(node.child_by_field_name("name"))
    if val is None or val.type not in FN_VALUE_KINDS:
        decls.append((node.end_byte, names))
    if track_prior and val is not None and not prior.isdisjoint(_refs(val)):
        prior.update(names)


def _fn_findings(path: str, fn: Node, body: Node) -> Iterator[Finding]:
    check_wf = _is_component_or_hook(fn)
    params = _pattern_names(fn.child_by_field_name("parameter"), fn.child_by_field_name("parameters"))
    decls: list[tuple[int, set[str]]] = []
    prior, seen = set[str](), 0
    for node in sp.owned_nodes(body, FUNCTION_KINDS):
        if node.type == "variable_declarator":
            _record_decl(node, decls, prior, track_prior=check_wf and seen > 0)
        if node.type != "call_expression":
            continue
        scoped = params.union(*(names for end_byte, names in decls if end_byte < node.start_byte))
        if (props := _query_props(node)) is not None and (f := _missing_key(path, node, props, scoped)) is not None:
            yield f
        if not check_wf or callee_of(node).rsplit(".", 1)[-1] != "useSuspenseQuery":
            continue
        args = node.child_by_field_name("arguments")
        if seen > 0 and prior.isdisjoint(set() if args is None else _refs(args)):
            yield _finding(path, node, Severity.WARNING, f"independent serial useSuspenseQuery; {WATERFALL_FIX}")
        seen += 1
        prior.update(_bound_names(node))


def _invalidate_finding(path: str, call: Node) -> Finding | None:
    if not callee_of(call).endswith(".invalidateQueries"):
        return None
    arg_list = [] if (a := call.child_by_field_name("arguments")) is None else a.named_children
    if not arg_list:
        return _finding(path, call, Severity.ERROR, f"invalidateQueries() called without filters; {INVALIDATE_FIX}")
    props, spread = _object_props(arg_list[0]) if arg_list[0].type == "object" else ({}, True)
    if spread or "queryKey" in props or "predicate" in props:
        return None
    return _finding(path, call, Severity.ERROR, f"invalidateQueries() lacks queryKey or predicate; {INVALIDATE_FIX}")


def _query_fetch_findings(path: str, fn_node: Node) -> Iterator[Finding]:
    for call in sp.typed_nodes(fn_node, "call_expression"):
        args = [] if (a := call.child_by_field_name("arguments")) is None else a.named_children
        if callee_of(call) not in FETCH_CALLEES or has_unknown_argument(args):
            continue
        second = args[1] if len(args) >= FETCH_INIT_ARGS and args[1].type == "object" else None
        opts, spread = _object_props(second) if second is not None else ({}, False)
        if len(args) < FETCH_INIT_ARGS or (second is not None and not spread and "signal" not in opts):
            yield _finding(path, call, Severity.WARNING, f"fetch() in queryFn omits AbortSignal; {SIGNAL_FIX}")


def check_query_safety(parsed: sp.ParsedFile) -> list[Finding]:
    if parsed.language not in SCRIPT_LANGUAGES or parsed.path.endswith(DECLARATION_SUFFIXES):
        return []
    if is_test_path(PurePath(parsed.path)):
        return []
    findings: list[Finding] = []
    for call in parsed.nodes_of("call_expression"):
        if (inv := _invalidate_finding(parsed.path, call)) is not None:
            findings.append(inv)
        if (props := _query_props(call)) is not None and (fn_node := props.get("queryFn")) is not None:
            findings.extend(_query_fetch_findings(parsed.path, fn_node))
    for fn in parsed.nodes_of("function_declaration", "arrow_function", "function_expression", "method_definition"):
        if (body := fn.child_by_field_name("body")) is not None:
            findings.extend(_fn_findings(parsed.path, fn, body))
    return findings


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="TanStack Query Keys, Cancellation, and Waterfalls",
    summary=(
        "TanStack Query checks in JS/TS/JSX/TSX: local values referenced in queryFn but missing from queryKey, "
        "independent serial useSuspenseQuery waterfalls, broad invalidateQueries() calls lacking queryKey or "
        "predicate, and fetch() calls inside queryFn omitting AbortSignal. Tests and .d.ts are exempt."
    ),
    run=requiring(mentions_any(REQUIRED_TEXT), check_query_safety),
)
