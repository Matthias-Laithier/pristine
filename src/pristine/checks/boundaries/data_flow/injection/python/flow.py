from dataclasses import dataclass, field

lazy from tree_sitter import Node

from pristine.syntax.nodes import SyntaxNode
from pristine.syntax.parsing import ParsedFile, node_text
from pristine.syntax.python_calls import import_bindings
from pristine.syntax.python_scopes import own_nodes

ASSIGNMENT_KINDS = frozenset({"assignment", "augmented_assignment"})
MUTATING_METHODS = frozenset(["append", "extend", "insert", "add", "update", "setdefault"])


@dataclass(frozen=True)
class FlowCache:
    bindings: dict[str, str]
    stores: dict[int, dict[str, list[SyntaxNode]]] = field(default_factory=dict)


def _new_flow_cache(parsed: ParsedFile) -> FlowCache:
    return FlowCache(import_bindings(parsed))


def flow_cache(parsed: ParsedFile) -> FlowCache:
    return parsed.shared(FlowCache, _new_flow_cache)


def _store_target(node: Node) -> str | None:
    if node.type in ASSIGNMENT_KINDS:
        target = node.child_by_field_name("left")
        holder = target.child_by_field_name("value") if target and target.type == "subscript" else target
        return node_text(holder) if holder and holder.type == "identifier" else None
    if node.type != "call":
        return None
    fn = node.child_by_field_name("function")
    if fn is None or fn.type != "attribute" or node_text(fn.child_by_field_name("attribute")) not in MUTATING_METHODS:
        return None
    receiver = fn.child_by_field_name("object")
    return node_text(receiver) if receiver and receiver.type == "identifier" else None


def _scope_stores(scope: Node, cache: FlowCache) -> dict[str, list[Node]]:
    if (cached := cache.stores.get(scope.id)) is not None:
        return cached
    stores: dict[str, list[Node]] = {}
    for node in own_nodes(scope):
        if (target := _store_target(node)) is not None:
            stores.setdefault(target, []).append(node)
    cache.stores[scope.id] = stores
    return stores


def assigned_values(scope: Node, name: str, before: Node, cache: FlowCache) -> list[Node]:
    earlier = [node for node in _scope_stores(scope, cache).get(name, ()) if node.end_byte < before.start_byte]
    stored = [v for n in earlier if n.type in ASSIGNMENT_KINDS and (v := n.child_by_field_name("right")) is not None]
    if not stored:
        return []
    arg_nodes = (n.child_by_field_name("arguments") for n in earlier if n.type == "call")
    return stored + [arg for args in arg_nodes if args is not None for arg in args.named_children]
