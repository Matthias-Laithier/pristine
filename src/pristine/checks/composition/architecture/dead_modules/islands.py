from collections import defaultdict

from pristine.imports.edges import ImportEdge

MIN_ISLAND_SIZE = 2


def _unvisited_steps(outgoing: dict[str, set[str]], node: str, visited: set[str]) -> list[tuple[str, bool]]:
    return [(nxt, False) for nxt in outgoing.get(node, ()) if nxt not in visited]


def _visit_from(start: str, outgoing: dict[str, set[str]], visited: set[str], order: list[str]) -> None:
    stack: list[tuple[str, bool]] = [(start, False)]
    while stack:
        node, done = stack.pop()
        if done:
            order.append(node)
        elif node not in visited:
            visited.add(node)
            stack.append((node, True))
            stack.extend(_unvisited_steps(outgoing, node, visited))


def _postorder(nodes: set[str], outgoing: dict[str, set[str]]) -> list[str]:
    visited, order = set[str](), list[str]()
    for start in sorted(nodes):
        if start not in visited:
            _visit_from(start, outgoing, visited, order)
    return order


def _collect_component(root: str, rev: dict[str, set[str]], assigned: set[str]) -> set[str]:
    comp, pending = set[str](), [root]
    while pending:
        cur = pending.pop()
        if cur in assigned:
            continue
        assigned.add(cur)
        comp.add(cur)
        pending.extend(nxt for nxt in rev.get(cur, ()) if nxt not in assigned)
    return comp


def _format_peers(comp: set[str]) -> dict[str, str]:
    return {n: ", ".join(sorted(comp - {n})[:3]) for n in comp}


def _is_closed_island(comp: set[str], prod_importers: dict[str, set[str]]) -> bool:
    return len(comp) >= MIN_ISLAND_SIZE and all(prod_importers.get(n, set()) <= comp for n in comp)


def dead_island_members(
    unreached: set[str], edges: list[ImportEdge], prod_importers: dict[str, set[str]]
) -> dict[str, str]:
    sub_out: dict[str, set[str]] = defaultdict(set)
    rev: dict[str, set[str]] = defaultdict(set)
    for edge in edges:
        if edge.source != edge.target and edge.source in unreached and edge.target in unreached:
            sub_out[edge.source].add(edge.target)
            rev[edge.target].add(edge.source)
    assigned, islands = set[str](), dict[str, str]()
    for root in reversed(_postorder(unreached, sub_out)):
        if root in assigned:
            continue
        comp = _collect_component(root, rev, assigned)
        if _is_closed_island(comp, prod_importers):
            islands.update(_format_peers(comp))
    return islands
