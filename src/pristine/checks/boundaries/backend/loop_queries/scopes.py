lazy from tree_sitter import Node

from pristine.syntax.calls import callee_of
from pristine.syntax.nodes import COMPREHENSION_KINDS
from pristine.syntax.parsing import ParsedFile, owned_nodes, subtree_nodes
from pristine.syntax.python_calls import qualified_callee
from pristine.syntax.python_scopes import ancestors

SCOPE_BREAK = frozenset({"function_definition", "lambda", "class_definition"})
SESSION_TYPES = frozenset({"AsyncSession", "Session"})
REDIS_TYPES = frozenset({"Redis", "AsyncRedis"})
DB_RECEIVER_TYPES = frozenset({"AsyncConnection", "Connection", "Pool", "Database", "Cursor", "AsyncCursor"})
REDIS_ROOTS = frozenset({"redis", "aioredis"})

type ScopeVars = tuple[frozenset[str], frozenset[str], frozenset[str]]
type MutableScope = tuple[set[str], set[str], set[str]]


def is_attr_name(node: Node) -> bool:
    p = node.parent
    return p is not None and p.type == "attribute" and node == p.child_by_field_name("attribute")


def is_var_ref(node: Node) -> bool:
    p = node.parent
    is_kw = p is not None and p.type == "keyword_argument" and node == p.child_by_field_name("name")
    return node.type == "identifier" and not is_attr_name(node) and not is_kw


def target_names(parsed: ParsedFile, node: Node | None) -> set[str]:
    if node is None:
        return set()
    t = parsed.text_of
    return {
        n
        for nd in subtree_nodes(node)
        if nd.type == "identifier" and not is_attr_name(nd) and (n := t(nd)) is not None and n != "_"
    }


def _type_names(parsed: ParsedFile, node: Node | None) -> set[str]:
    if node is None:
        return set()
    t = parsed.text_of
    return {
        name
        for c in subtree_nodes(node)
        if c.type == "identifier"
        and (c.parent is None or c.parent.type != "attribute" or is_attr_name(c))
        and (name := t(c)) is not None
    }


def _add_factory(name: str, node: Node | None, bindings: dict[str, str], found: MutableScope) -> None:
    expr = node.named_children[0] if node is not None and node.type == "await" and node.named_children else node
    if expr is None or expr.type != "call":
        return
    raw = callee_of(expr)
    q = qualified_callee(raw, bindings) or raw
    tail = raw.rsplit(".", 1)[-1]
    if tail in SESSION_TYPES or q.endswith((".Session", ".AsyncSession")):
        found[0].add(name)
    if (
        q.partition(".")[0] in REDIS_ROOTS
        or tail in REDIS_TYPES
        or (tail == "from_url" and (raw == "from_url" or "redis" in q.lower()))
    ):
        found[1].add(name)


def _add_typed(name: str, types: set[str], found: MutableScope) -> None:
    if types & SESSION_TYPES:
        found[0].add(name)
    if types & REDIS_TYPES:
        found[1].add(name)
    if types & DB_RECEIVER_TYPES:
        found[2].add(name)


def _param_name(parsed: ParsedFile, param: Node) -> str | None:
    name_node = param.child_by_field_name("name")
    if name_node is None and param.type == "typed_parameter":
        name_node = next((c for c in param.named_children if c.type == "identifier"), None)
    return parsed.text_of(name_node)


def _record_binding(parsed: ParsedFile, node: Node, bindings: dict[str, str], found: MutableScope) -> None:
    if node.type == "assignment":
        left = node.child_by_field_name("left")
        if left is not None and left.type == "identifier" and (name := parsed.text_of(left)) is not None:
            _add_typed(name, _type_names(parsed, node.child_by_field_name("type")), found)
            _add_factory(name, node.child_by_field_name("right"), bindings, found)
    elif node.type == "with_item":
        val = node.child_by_field_name("value")
        expr = val.named_children[0] if val is not None and val.type == "as_pattern" and val.named_children else None
        if (
            val is not None
            and expr is not None
            and (alias := parsed.text_of(val.child_by_field_name("alias"))) is not None
        ):
            _add_factory(alias, expr, bindings, found)


def collect_scope(parsed: ParsedFile, scope: Node, bindings: dict[str, str]) -> ScopeVars:
    found: MutableScope = (set(), set(), set())
    params = scope.child_by_field_name("parameters")
    for param in () if params is None else params.named_children:
        if (name := _param_name(parsed, param)) is not None:
            _add_typed(name, _type_names(parsed, param.child_by_field_name("type")), found)
    body = scope.child_by_field_name("body") if scope.type == "function_definition" else scope
    for node in () if body is None else owned_nodes(body, SCOPE_BREAK):
        if node.type in {"assignment", "with_item"}:
            _record_binding(parsed, node, bindings, found)
    return frozenset(found[0]), frozenset(found[1]), frozenset(found[2])


class ScopeCache:
    def __init__(self, parsed: ParsedFile, bindings: dict[str, str]) -> None:
        self.parsed, self.bindings = parsed, bindings
        self._module: ScopeVars | None = None
        self._funcs: dict[Node, ScopeVars] = {}
        self._loops: dict[Node, ScopeVars] = {}

    def for_loop(self, loop: Node) -> ScopeVars:
        if (cached := self._loops.get(loop)) is not None:
            return cached
        if self._module is None:
            self._module = collect_scope(self.parsed, self.parsed.root, self.bindings)
        fns = [a for a in ancestors(loop) if a.type == "function_definition"]
        if not fns:
            self._loops[loop] = self._module
            return self._module
        s, r, d = set(self._module[0]), set(self._module[1]), set(self._module[2])
        for fn in fns:
            if fn not in self._funcs:
                self._funcs[fn] = collect_scope(self.parsed, fn, self.bindings)
            fs, fr, fd = self._funcs[fn]
            s.update(fs)
            r.update(fr)
            d.update(fd)
        self._loops[loop] = result = (frozenset(s), frozenset(r), frozenset(d))
        return result


def _comp_children(parsed: ParsedFile, comp: Node, active: frozenset[str]) -> list[tuple[Node, frozenset[str]]]:
    for_clauses = [c for c in comp.named_children if c.type == "for_in_clause"]
    first = for_clauses[0] if for_clauses else None
    inner = active - {n for clause in for_clauses for n in target_names(parsed, clause.child_by_field_name("left"))}
    next_items: list[tuple[Node, frozenset[str]]] = []
    for child in comp.named_children:
        if child == first:
            right = child.child_by_field_name("right")
            next_items.extend(() if right is None else ((right, active),))
        elif inner:
            next_items.append((child, inner))
    return next_items


def expr_refs_targets(parsed: ParsedFile, root: Node, targets: frozenset[str]) -> bool:
    t = parsed.text_of
    root_text = t(root) or ""
    if not any(target in root_text for target in targets):
        return False
    pending: list[tuple[Node, frozenset[str]]] = [(root, targets)]
    while pending:
        node, active = pending.pop()
        if node.type in SCOPE_BREAK:
            continue
        if node.type in COMPREHENSION_KINDS:
            pending.extend(_comp_children(parsed, node, active))
            continue
        if is_var_ref(node) and t(node) in active:
            return True
        pending.extend((child, active) for child in node.named_children)
    return False
