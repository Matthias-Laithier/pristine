from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.frontend import jsx_nodes as jn
from pristine.reports.findings import Finding, Severity
from pristine.syntax import parsing as sp
from pristine.syntax.parsing import JSX_KINDS

USE_STATE_CALLEES = frozenset({"useState", "React.useState"})
QUERY_HOOKS = frozenset({"useQuery", "useSuspenseQuery", "useInfiniteQuery"})
LOADING_STATE_NAMES = frozenset(
    {"isLoading", "loading", "isSubmitting", "submitting", "isSaving", "saving", "isPending", "pending"}
)
QUERY_LOADING_NAMES = frozenset({"isLoading", "loading", "isFetching", "fetching"})
STATIC_INDEX_KINDS = frozenset({"string", "number"})
DOM_MUTATION_CALLS = frozenset({"document.body.appendChild"})
DOM_QUERY_CALLS = frozenset({"document.getElementById", "document.querySelector", "document.querySelectorAll"})
DOM_TOKENS = ("getElementById", "querySelector", "appendChild", "innerHTML")
MIN_JSX_MAP_PROPS = 2
MUTATION_STATE_MSG = "use mutation.isPending instead of duplicating loading state with useState"
QUERY_STATE_MSG = "use query.isPending or query.isFetching instead of duplicating loading state with useState"
JSX_MAP_MSG = (
    "building a JSX element map in render eagerly creates every branch; "
    "use a switch/helper component or hoist static elements to module scope"
)
IMPERATIVE_DOM_MSG = "avoid imperative DOM manipulation in React components; use refs and declarative JSX"


def _is_component(parsed: sp.ParsedFile, fn: Node, cache: dict[int, bool]) -> bool:
    if (cached := cache.get(fn.id)) is None:
        cached = cache[fn.id] = (
            fn.type in jn.SCRIPT_FN_KINDS and jn.scope_role(parsed, fn, require_jsx_for_named=True)[1]
        )
    return cached


def _inside_component(parsed: sp.ParsedFile, node: Node, cache: dict[int, bool]) -> bool:
    holder = node.parent
    while holder is not None:
        if holder.type in jn.SCRIPT_FN_KINDS and _is_component(parsed, holder, cache):
            return True
        holder = holder.parent
    return False


def _false_state_name(parsed: sp.ParsedFile, decl: Node) -> str:
    pat = decl.child_by_field_name("name")
    if pat is None or pat.type != "array_pattern":
        return ""
    val = jn.unwrap_parens(decl.child_by_field_name("value"))
    if val is None or val.type != "call_expression" or jn.callee_text(parsed, val) not in USE_STATE_CALLEES:
        return ""
    slots = jn.non_comment_children(pat)
    name = (parsed.text_of(slots[0]) or "") if slots and slots[0].type == "identifier" else ""
    args = val.child_by_field_name("arguments")
    arg_nodes = jn.non_comment_children(args) if args is not None else []
    return name if name and arg_nodes and arg_nodes[0].type == "false" else ""


def _mutation_state_findings(parsed: sp.ParsedFile, check_id: str) -> Iterator[Finding]:
    mutation_fns, query_fns = set[int](), set[int]()
    for call in parsed.nodes_of("call_expression"):
        tail = jn.callee_text(parsed, call).rsplit(".", 1)[-1]
        if tail != "useMutation" and tail not in QUERY_HOOKS:
            continue
        fn = jn.enclosing_body_function(call)
        if fn is not None and jn.scope_role(parsed, fn, require_jsx_for_named=False)[0] is not None:
            (mutation_fns if tail == "useMutation" else query_fns).add(fn.id)
    if not mutation_fns and not query_fns:
        return
    for decl in parsed.nodes_of("variable_declarator"):
        if not (name := _false_state_name(parsed, decl)) or (fn := jn.enclosing_body_function(decl)) is None:
            continue
        if fn.id in mutation_fns and name in LOADING_STATE_NAMES:
            yield Finding(parsed.path, sp.line_of(decl), check_id, Severity.WARNING, f"'{name}': {MUTATION_STATE_MSG}")
        elif fn.id in query_fns and name in QUERY_LOADING_NAMES:
            yield Finding(parsed.path, sp.line_of(decl), check_id, Severity.WARNING, f"'{name}': {QUERY_STATE_MSG}")


def _jsx_prop_count(obj: Node) -> int:
    count = 0
    for child in obj.named_children:
        if child.type != "pair":
            continue
        val = jn.unwrap_parens(child.child_by_field_name("value"))
        if val is not None and val.type in JSX_KINDS:
            count += 1
    return count


def _is_dynamic_index(sub: Node) -> bool:
    idx = jn.unwrap_parens(sub.child_by_field_name("index"))
    return idx is not None and idx.type not in STATIC_INDEX_KINDS


def _immediately_indexed(obj: Node) -> bool:
    cur = obj
    while cur.parent is not None and cur.parent.type == "parenthesized_expression":
        cur = cur.parent
    parent = cur.parent
    return (
        parent is not None
        and parent.type == "subscript_expression"
        and parent.child_by_field_name("object") == cur
        and _is_dynamic_index(parent)
    )


def _assigned_map_name(parsed: sp.ParsedFile, obj: Node) -> str:
    cur = obj
    while cur.parent is not None and cur.parent.type == "parenthesized_expression":
        cur = cur.parent
    parent = cur.parent
    if parent is None or parent.type != "variable_declarator" or parent.child_by_field_name("value") != cur:
        return ""
    target = parent.child_by_field_name("name")
    return (parsed.text_of(target) or "") if target is not None and target.type == "identifier" else ""


def _jsx_map_findings(parsed: sp.ParsedFile, comp_cache: dict[int, bool], check_id: str) -> Iterator[Finding]:
    local_maps: dict[tuple[int, str], Node] = {}
    for obj in parsed.nodes_of("object"):
        if _jsx_prop_count(obj) < MIN_JSX_MAP_PROPS:
            continue
        fn = jn.enclosing_body_function(obj)
        if fn is None or not _is_component(parsed, fn, comp_cache):
            continue
        if _immediately_indexed(obj):
            yield Finding(parsed.path, sp.line_of(obj), check_id, Severity.WARNING, JSX_MAP_MSG)
        elif name := _assigned_map_name(parsed, obj):
            local_maps[(fn.id, name)] = obj
    if not local_maps:
        return
    flagged: set[int] = set()
    for sub in parsed.nodes_of("subscript_expression"):
        target = jn.unwrap_parens(sub.child_by_field_name("object"))
        if target is None or target.type != "identifier" or not _is_dynamic_index(sub):
            continue
        fn = jn.enclosing_body_function(sub)
        obj = None if fn is None else local_maps.get((fn.id, parsed.text_of(target) or ""))
        if obj is not None and obj.id not in flagged:
            flagged.add(obj.id)
            yield Finding(parsed.path, sp.line_of(obj), check_id, Severity.WARNING, JSX_MAP_MSG)


def _is_focus_call(parsed: sp.ParsedFile, call: Node) -> bool:
    cur = call
    while cur.parent is not None and cur.parent.type in {"parenthesized_expression", "non_null_expression"}:
        cur = cur.parent
    member = cur.parent
    if member is None or member.type != "member_expression" or member.child_by_field_name("object") != cur:
        return False
    if parsed.text_of(member.child_by_field_name("property")) != "focus":
        return False
    outer = member.parent
    return outer is not None and outer.type == "call_expression" and outer.child_by_field_name("function") == member


def _dom_call_severity(parsed: sp.ParsedFile, call: Node) -> Severity | None:
    callee = jn.callee_text(parsed, call)
    if callee in DOM_MUTATION_CALLS:
        return Severity.ERROR
    if callee not in DOM_QUERY_CALLS:
        return None
    if callee == "document.getElementById" and _is_focus_call(parsed, call):
        return None
    return Severity.WARNING


def _imperative_dom_findings(parsed: sp.ParsedFile, comp_cache: dict[int, bool], check_id: str) -> Iterator[Finding]:
    text = parsed.text
    for call in parsed.nodes_of("call_expression"):
        if (severity := _dom_call_severity(parsed, call)) is not None and _inside_component(parsed, call, comp_cache):
            yield Finding(parsed.path, sp.line_of(call), check_id, severity, IMPERATIVE_DOM_MSG)
    if "innerHTML" not in text:
        return
    for assign in parsed.nodes_of("assignment_expression", "augmented_assignment_expression"):
        left = assign.child_by_field_name("left")
        if (
            left is not None
            and left.type == "member_expression"
            and parsed.text_of(left.child_by_field_name("property")) == "innerHTML"
            and _inside_component(parsed, assign, comp_cache)
        ):
            yield Finding(parsed.path, sp.line_of(assign), check_id, Severity.ERROR, IMPERATIVE_DOM_MSG)


def react_slop_findings(parsed: sp.ParsedFile, check_id: str) -> Iterator[Finding]:
    text = parsed.text
    if "useState" in text and ("useMutation" in text or "Query" in text):
        yield from _mutation_state_findings(parsed, check_id)
    if parsed.language not in jn.JSX_LANGUAGES or "<" not in text or not jn.has_jsx(parsed):
        return
    comp_cache: dict[int, bool] = {}
    if "[" in text:
        yield from _jsx_map_findings(parsed, comp_cache, check_id)
    if any(token in text for token in DOM_TOKENS):
        yield from _imperative_dom_findings(parsed, comp_cache, check_id)
