lazy from tree_sitter import Node

from pristine.syntax.calls import callee_of
from pristine.syntax.nodes import COMPREHENSION_KINDS
from pristine.syntax.parsing import node_text, owned_nodes, subtree_nodes
from pristine.syntax.python_calls import qualified_callee
from pristine.syntax.python_scopes import ancestors

SCOPE_BREAK = frozenset({"function_definition", "lambda", "class_definition"})
SESSION_TYPES = frozenset({"AsyncSession", "Session"})
REDIS_TYPES = frozenset({"Redis", "AsyncRedis"})
DB_RECEIVER_TYPES = frozenset({"AsyncConnection", "Connection", "Pool", "Database", "Cursor", "AsyncCursor"})

type ScopeVars = tuple[frozenset[str], frozenset[str], frozenset[str]]


def is_attr_name(node: Node) -> bool:
    parent = node.parent
    return parent is not None and parent.type == "attribute" and node == parent.child_by_field_name("attribute")


def is_var_ref(node: Node) -> bool:
    parent = node.parent
    is_kw = parent is not None and parent.type == "keyword_argument" and node == parent.child_by_field_name("name")
    return node.type == "identifier" and not is_attr_name(node) and not is_kw


def target_names(node: Node | None) -> set[str]:
    if node is None:
        return set()
    return {
        name
        for nd in subtree_nodes(node)
        if nd.type == "identifier" and not is_attr_name(nd) and (name := node_text(nd)) is not None and name != "_"
    }


def _type_names(node: Node | None) -> set[str]:
    nodes = () if node is None else subtree_nodes(node)
    return {
        text
        for c in nodes
        if c.type == "identifier"
        and (c.parent is None or c.parent.type != "attribute" or is_attr_name(c))
        and (text := node_text(c)) is not None
    }


def _is_redis_factory(node: Node | None, bindings: dict[str, str]) -> bool:
    expr = node.named_children[0] if node is not None and node.type == "await" and node.named_children else node
    if expr is None or expr.type != "call":
        return False
    raw = callee_of(expr)
    qualified = qualified_callee(raw, bindings) or raw
    tail = raw.rsplit(".", 1)[-1]
    return (
        qualified.split(".")[0] in {"redis", "aioredis"}
        or tail in REDIS_TYPES
        or (tail == "from_url" and (raw == "from_url" or "redis" in qualified.lower()))
    )


def _is_session_factory(node: Node | None, bindings: dict[str, str]) -> bool:
    expr = node.named_children[0] if node is not None and node.type == "await" and node.named_children else node
    if expr is None or expr.type != "call":
        return False
    raw = callee_of(expr)
    qualified = qualified_callee(raw, bindings) or raw
    return raw.rsplit(".", 1)[-1] in SESSION_TYPES or qualified.endswith((".Session", ".AsyncSession"))


def _param_name(param: Node) -> str | None:
    name_node = param.child_by_field_name("name")
    if name_node is None and param.type == "typed_parameter":
        name_node = next((c for c in param.named_children if c.type == "identifier"), None)
    return node_text(name_node)


def _record_binding(node: Node, bindings: dict[str, str], sessions: set[str], redises: set[str], dbs: set[str]) -> None:
    if node.type == "assignment":
        left = node.child_by_field_name("left")
        name = node_text(left) if left is not None and left.type == "identifier" else None
        if name is None:
            return
        types, right = _type_names(node.child_by_field_name("type")), node.child_by_field_name("right")
        if types & SESSION_TYPES or _is_session_factory(right, bindings):
            sessions.add(name)
        if types & REDIS_TYPES or _is_redis_factory(right, bindings):
            redises.add(name)
        if types & DB_RECEIVER_TYPES:
            dbs.add(name)
    elif node.type == "with_item":
        val = node.child_by_field_name("value")
        expr = val.named_children[0] if val is not None and val.type == "as_pattern" and val.named_children else None
        alias = node_text(val.child_by_field_name("alias")) if val is not None and expr is not None else None
        if alias is not None and _is_redis_factory(expr, bindings):
            redises.add(alias)
        if alias is not None and _is_session_factory(expr, bindings):
            sessions.add(alias)


def collect_scope(scope: Node, bindings: dict[str, str]) -> ScopeVars:
    sessions, redises, dbs = set[str](), set[str](), set[str]()
    params = scope.child_by_field_name("parameters")
    for param in [] if params is None else params.named_children:
        name, types = _param_name(param), _type_names(param.child_by_field_name("type"))
        if name is not None and types & SESSION_TYPES:
            sessions.add(name)
        if name is not None and types & REDIS_TYPES:
            redises.add(name)
        if name is not None and types & DB_RECEIVER_TYPES:
            dbs.add(name)
    body = scope.child_by_field_name("body") if scope.type == "function_definition" else scope
    for node in [] if body is None else owned_nodes(body, SCOPE_BREAK):
        _record_binding(node, bindings, sessions, redises, dbs)
    return frozenset(sessions), frozenset(redises), frozenset(dbs)


class ScopeCache:
    def __init__(self, root: Node, bindings: dict[str, str]) -> None:
        self.bindings = bindings
        self.module_vars = collect_scope(root, bindings)
        self.functions: dict[Node, ScopeVars] = {}

    def for_loop(self, loop: Node) -> ScopeVars:
        sessions, redises, dbs = set(self.module_vars[0]), set(self.module_vars[1]), set(self.module_vars[2])
        for fn in (a for a in ancestors(loop) if a.type == "function_definition"):
            if fn not in self.functions:
                self.functions[fn] = collect_scope(fn, self.bindings)
            s, r, d = self.functions[fn]
            sessions.update(s)
            redises.update(r)
            dbs.update(d)
        return frozenset(sessions), frozenset(redises), frozenset(dbs)


def _comp_children(comp: Node, active: frozenset[str]) -> list[tuple[Node, frozenset[str]]]:
    for_clauses = [c for c in comp.named_children if c.type == "for_in_clause"]
    first = for_clauses[0] if for_clauses else None
    inner = active - {name for clause in for_clauses for name in target_names(clause.child_by_field_name("left"))}
    next_items: list[tuple[Node, frozenset[str]]] = []
    for child in comp.named_children:
        if child == first:
            right = child.child_by_field_name("right")
            next_items.extend([] if right is None else [(right, active)])
        elif inner:
            next_items.append((child, inner))
    return next_items


def expr_refs_targets(root: Node, targets: frozenset[str]) -> bool:
    pending: list[tuple[Node, frozenset[str]]] = [(root, targets)]
    while pending:
        node, active = pending.pop()
        if node.type in SCOPE_BREAK:
            continue
        if node.type in COMPREHENSION_KINDS:
            pending.extend(_comp_children(node, active))
            continue
        if is_var_ref(node) and node_text(node) in active:
            return True
        pending.extend((child, active) for child in node.named_children)
    return False
