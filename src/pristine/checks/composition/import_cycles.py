from collections import defaultdict

from pristine.checks.definitions import PathCheck
from pristine.imports.cycles import ImportCycle, shortest_cycle
from pristine.imports.edges import ImportEdge
from pristine.imports.repository.graph import FULL_GRAPH_READERS, repository_import_graph
from pristine.reports.findings import Finding, Severity

CHECK_ID = "DEP-3"
DONE_INDEX = 1 << 30
CYCLE_FIXES = (
    "move the shared contract into a lower-level module that depends on neither side, invert one dependency "
    "through a contract wired at the composition root, or merge modules that cannot be separated"
)


def cycle_finding(cycle: ImportCycle, line: int) -> Finding:
    description = " -> ".join(cycle.path)
    if cycle.component_size != len(cycle.path) - 1:
        description = f"{description}, one of the cycles among {cycle.component_size} mutually dependent files"
    return Finding(cycle.path[0], line, CHECK_ID, Severity.ERROR, f"import cycle {description}; {CYCLE_FIXES}")


def _build_adjacency(edges: list[ImportEdge]) -> tuple[dict[str, list[str]], set[str]]:
    adj: dict[str, list[str]] = defaultdict(list)
    targets: set[str] = set()
    targets_add = targets.add
    for edge in edges:
        if edge.source != edge.target:
            adj[edge.source].append(edge.target)
            targets_add(edge.target)
    return adj, adj.keys() & targets


def _pop_scc(node: str, stack: list[str], index: dict[str, int], components: list[set[str]]) -> None:
    comp: list[str] = []
    while True:
        member = stack.pop()
        index[member] = DONE_INDEX
        comp.append(member)
        if member == node:
            break
    if len(comp) > 1:
        components.append(set(comp))


def _advance_frame(
    node: str, nbrs: list[str], pos: int, active: set[str], index: dict[str, int], low: dict[str, int]
) -> tuple[int, str | None]:
    n_len, index_get = len(nbrs), index.get
    while pos < n_len:
        nxt = nbrs[pos]
        pos += 1
        if nxt not in active:
            continue
        if (nxt_idx := index_get(nxt)) is None:
            return pos, nxt
        low[node] = min(low[node], nxt_idx)
    return pos, None


def _explore_from(
    start: str,
    adj: dict[str, list[str]],
    active: set[str],
    index: dict[str, int],
    low: dict[str, int],
    stack: list[str],
    components: list[set[str]],
    counter: int,
) -> int:
    index[start] = low[start] = counter
    counter += 1
    stack.append(start)
    f_node, f_nbrs, f_pos = [start], [adj[start]], [0]
    while f_node:
        pos, child = _advance_frame(f_node[-1], f_nbrs[-1], f_pos[-1], active, index, low)
        if child is not None:
            f_pos[-1], index[child], low[child], counter = pos, counter, counter, counter + 1
            stack.append(child)
            f_node.append(child)
            f_nbrs.append(adj[child])
            f_pos.append(0)
            continue
        node, _, _ = f_node.pop(), f_nbrs.pop(), f_pos.pop()
        if f_node and low[node] < low[f_node[-1]]:
            low[f_node[-1]] = low[node]
        if low[node] == index[node]:
            _pop_scc(node, stack, index, components)
    return counter


def _cyclic_sccs(adj: dict[str, list[str]], active: set[str]) -> list[set[str]]:
    index, low, stack, components, counter = dict[str, int](), dict[str, int](), list[str](), list[set[str]](), 0
    for start in active:
        if start not in index:
            counter = _explore_from(start, adj, active, index, low, stack, components, counter)
    return components


def _first_edge_lines(edges: list[ImportEdge], needed: set[tuple[str, str]]) -> dict[tuple[str, str], int]:
    lines: dict[tuple[str, str], int] = {}
    for edge in edges:
        pair = (edge.source, edge.target)
        if pair in needed and (pair not in lines or edge.line < lines[pair]):
            lines[pair] = edge.line
    return lines


def _has_graph_file(paths: list[str]) -> bool:
    return any((dot := path.rfind(".")) > path.rfind("/") + 1 and path[dot:] in FULL_GRAPH_READERS for path in paths)


def _component_cycle(component: set[str], adj: dict[str, list[str]], start: str) -> ImportCycle:
    sub = {m: sorted({t for t in adj[m] if t in component}) for m in component}
    return ImportCycle(shortest_cycle(sub, component, start), len(component))


def check_import_cycles(paths: list[str]) -> list[Finding]:
    if not _has_graph_file(paths):
        return []
    _, edges = repository_import_graph(paths)
    adj, active = _build_adjacency(edges)
    if not active:
        return []
    checked = set(paths)
    cycles = [
        _component_cycle(component, adj, min(overlap))
        for component in _cyclic_sccs(adj, active)
        if (overlap := component & checked)
    ]
    if not cycles:
        return []
    cycles.sort(key=lambda c: c.path[0])
    lines = _first_edge_lines(edges, {(cycle.path[0], cycle.path[1]) for cycle in cycles})
    return [cycle_finding(cycle, lines[cycle.path[0], cycle.path[1]]) for cycle in cycles]


CHECK = PathCheck(
    check_id=CHECK_ID,
    title="Import Cycles",
    summary=(
        "Import cycles between files. Python imports, including lazy, dynamic with literal names, and "
        "TYPE_CHECKING ones, and relative TS and JS imports, including type-only ones, that resolve with "
        "certainty to a file of the repository. Cycles are reported when they pass through a checked file."
    ),
    run=check_import_cycles,
)
