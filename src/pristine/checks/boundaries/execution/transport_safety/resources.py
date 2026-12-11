from collections import defaultdict
from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of, node_text, owned_nodes
from pristine.syntax.python_calls import keyword_values, positional_arguments, qualified_callee
from pristine.syntax.python_scopes import ancestors

type ManagedSets = tuple[set[str], set[str], set[str], set[str]]
MANAGED_CLIENTS = frozenset({"httpx.Client", "httpx.AsyncClient", "aiohttp.ClientSession"})
MANAGED_RESOURCES = frozenset({"builtins.open", "io.open", "tempfile.NamedTemporaryFile", "subprocess.Popen"})
CLOSE_METHODS, ENTER_METHODS = frozenset({"close", "aclose"}), frozenset({"enter_context", "enter_async_context"})
FINALLY_METHODS = frozenset({"close", "release", "wait", "communicate"})
SCOPE_BREAKS = frozenset({"function_definition", "lambda"})
DIRECT_EXITS = frozenset({"with_item", "return_statement", "yield"})
CONDITIONAL_TESTS = frozenset(
    {"if_statement", "elif_clause", "while_statement", "not_operator", "conditional_expression"}
)
CLIENT_FIX = "open HTTP clients with 'with' / 'async with' or inject a shared client from the composition root"
RESOURCE_FIX = "manage resources with 'with' / 'ExitStack' or clean them up in a 'try...finally' block"


def unwrap_parens(node: Node | None) -> Node | None:
    while node is not None and node.type == "parenthesized_expression":
        node = node.named_children[0] if node.named_children else None
    return node


def _is_attr_assign(node: Node) -> bool:
    left = node.child_by_field_name("left") if node.type == "assignment" else None
    return left is not None and left.type == "attribute"


def _in_context_or_return(node: Node) -> bool:
    for h in ancestors(node):
        if h.type in SCOPE_BREAKS:
            return False
        if h.type in DIRECT_EXITS or _is_attr_assign(h):
            return True
        if h.type == "call" and callee_of(h).rsplit(".", 1)[-1] in ENTER_METHODS:
            return True
    return False


def _direct_ids(node: Node) -> set[str]:
    return {
        node_text(item) or ""
        for child in node.named_children
        if (u := unwrap_parens(child)) is not None
        for item in (u.named_children if u.type in {"tuple", "expression_list"} else [u])
        if item.type == "identifier"
    }


def _managed_names(node: Node) -> set[str]:
    if node.type == "call":
        args = node.child_by_field_name("arguments")
        return _direct_ids(args) if args and callee_of(node).rsplit(".", 1)[-1] in ENTER_METHODS else set()
    if node.type == "with_item":
        val = node.child_by_field_name("value") or (node.named_children[0] if node.named_children else None)
        inner = val.named_children[0] if val is not None and val.type == "as_pattern" and val.named_children else val
        t = unwrap_parens(inner)
        return {node_text(t) or ""} if t is not None and t.type == "identifier" else set()
    if node.type in {"return_statement", "yield"}:
        return _direct_ids(node)
    if _is_attr_assign(node):
        r = unwrap_parens(node.child_by_field_name("right"))
        return {node_text(r) or ""} if r is not None and r.type == "identifier" else set()
    return set()


def _classify_call(call: Node, bindings: dict[str, str]) -> tuple[str, str, str] | None:
    raw = callee_of(call)
    qualified = qualified_callee(raw, bindings)
    if qualified in MANAGED_CLIENTS:
        return "client", qualified, ""
    if (raw == "open" and "open" not in bindings) or qualified in MANAGED_RESOURCES:
        return "resource", qualified or "open", ""
    recv, dot, method = raw.rpartition(".")
    return ("lock", raw, recv) if dot and method == "acquire" and recv else None


def _fn_sets(fn: Node) -> ManagedSets:
    nodes = list(owned_nodes(fn, SCOPE_BREAKS))
    calls = [n for n in nodes if n.type == "call"]
    closed = {r for c in calls for r, d, m in (callee_of(c).rpartition("."),) if d and m in CLOSE_METHODS}
    fin = [c for n in nodes if n.type == "finally_clause" for c in owned_nodes(n, SCOPE_BREAKS) if c.type == "call"]
    cleaned = {r for c in fin for r, d, m in (callee_of(c).rpartition("."),) if d and m in FINALLY_METHODS}
    handed: set[str] = set()
    for c in calls:
        args, tail = c.child_by_field_name("arguments"), callee_of(c).rsplit(".", 1)[-1]
        if args is not None and tail and (tail[0].isupper() or tail.startswith("_")):
            handed.update(_direct_ids(args))
    return {name for node in nodes for name in _managed_names(node)}, closed, cleaned, handed


def _is_managed(kind: str, label: str, recv: str, call: Node, sets: ManagedSets) -> bool:
    managed, closed, cleaned, handed = sets
    p = call.parent
    left = p.child_by_field_name("left") if p is not None and p.type == "assignment" else None
    local = node_text(left) if left is not None and left.type == "identifier" else None
    if kind == "client":
        return local is not None and (local in managed or local in closed)
    if kind == "lock":
        return recv in cleaned or (local is not None and (local in managed or local in cleaned))
    return local is not None and (
        local in managed or local in cleaned or (label == "subprocess.Popen" and local in handed)
    )


def _is_nonblocking_or_timed_acquire(call: Node) -> bool:
    args_node = call.child_by_field_name("arguments")
    if args_node is None:
        return False
    args = args_node.named_children
    kwargs = keyword_values(args)
    if "timeout" in kwargs:
        return True
    if (blocking := unwrap_parens(kwargs.get("blocking"))) is not None and blocking.type == "false":
        return True
    pos = positional_arguments(args)
    return bool(pos) and (first := unwrap_parens(pos[0])) is not None and first.type == "false"


def _in_conditional_test(node: Node) -> bool:
    for h in ancestors(node):
        if h.type in SCOPE_BREAKS or h.type == "block":
            return False
        if h.type in CONDITIONAL_TESTS:
            return True
    return False


def _unmanaged_finding(path: str, check_id: str, c: Node, k: str, lbl: str) -> Finding:
    sev, fix = (Severity.ERROR, CLIENT_FIX) if k == "client" else (Severity.WARNING, RESOURCE_FIX)
    return Finding(path, line_of(c), check_id, sev, f"opens '{lbl}()' without a context manager or close; {fix}")


def python_managed_findings(parsed: ParsedFile, check_id: str, bindings: dict[str, str]) -> Iterator[Finding]:
    by_fn: dict[Node, list[tuple[Node, str, str, str]]] = defaultdict(list)
    for call in parsed.nodes_of("call"):
        if (info := _classify_call(call, bindings)) is None or _in_context_or_return(call):
            continue
        if info[0] == "lock" and _is_nonblocking_or_timed_acquire(call) and _in_conditional_test(call):
            continue
        scope = next((parent for parent in ancestors(call) if parent.type in SCOPE_BREAKS), None)
        if scope is not None and scope.type == "function_definition":
            by_fn[scope].append((call, *info))
    for fn, calls in by_fn.items():
        s = _fn_sets(fn)
        yield from (
            _unmanaged_finding(parsed.path, check_id, c, k, b) for c, k, b, r in calls if not _is_managed(k, b, r, c, s)
        )
