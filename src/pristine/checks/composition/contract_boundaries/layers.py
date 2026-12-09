from collections import defaultdict, deque
from pathlib import PurePosixPath

from pristine.contract.loading import matches_glob
from pristine.files.path_roles import is_test_path
from pristine.imports.edges import ImportEdge
from pristine.reports.findings import Finding, Severity

CHECK_ID = "DEP-7"

type Violation = tuple[list[str], int] | None


def _matches_layer(path: str, layer: str, parts: tuple[str, ...]) -> bool:
    if "/" in layer or "*" in layer:
        return matches_glob(path, layer)
    return layer in parts


def layer_index(path: str, layers: tuple[str, ...]) -> int | None:
    parts = PurePosixPath(path).parent.parts
    return next((index for index, layer in enumerate(layers) if _matches_layer(path, layer, parts)), None)


def _outgoing_non_test(edges: list[ImportEdge], test_nodes: set[str]) -> dict[str, list[str]]:
    outgoing: dict[str, set[str]] = defaultdict(set)
    for edge in edges:
        if edge.source not in test_nodes and edge.target not in test_nodes:
            outgoing[edge.source].add(edge.target)
    return {source: sorted(targets) for source, targets in outgoing.items()}


def _reconstruct_chain(parents: dict[str, str | None], end: str) -> list[str]:
    chain: list[str] = []
    node: str | None = end
    while node is not None:
        chain.append(node)
        node = parents[node]
    chain.reverse()
    return chain


def _step_layer_bfs(
    current: str,
    source_layer: int,
    outgoing: dict[str, list[str]],
    node_layers: dict[str, int | None],
    queue: deque[str],
    parents: dict[str, str | None],
) -> Violation:
    for nxt in outgoing.get(current, ()):
        if nxt in parents:
            continue
        parents[nxt] = current
        nxt_layer = node_layers.get(nxt)
        if nxt_layer is not None and source_layer > nxt_layer:
            return _reconstruct_chain(parents, nxt), nxt_layer
        if nxt_layer is None:
            queue.append(nxt)
    return None


def _transitive_violation(
    start: str,
    source_layer: int,
    outgoing: dict[str, list[str]],
    node_layers: dict[str, int | None],
    memo: dict[tuple[str, int], Violation],
) -> Violation:
    key = (start, source_layer)
    if key in memo:
        return memo[key]
    queue: deque[str] = deque([start])
    parents: dict[str, str | None] = {start: None}
    while queue:
        result = _step_layer_bfs(queue.popleft(), source_layer, outgoing, node_layers, queue, parents)
        if result is not None:
            memo[key] = result
            return result
    memo[key] = None
    return None


def _direct_layer_finding(
    edge: ImportEdge, layers: tuple[str, ...], source_layer: int, target_layer: int, flow: str
) -> Finding | None:
    if source_layer <= target_layer:
        return None
    message = (
        f"layer '{layers[source_layer]}' imports broader layer '{layers[target_layer]}' ({edge.target}); "
        f"keep imports flowing one way down ({flow})"
    )
    return Finding(edge.source, edge.line, CHECK_ID, Severity.ERROR, message)


def _edge_layer_finding(
    edge: ImportEdge,
    layers: tuple[str, ...],
    flow: str,
    outgoing: dict[str, list[str]],
    node_layers: dict[str, int | None],
    test_nodes: set[str],
    memo: dict[tuple[str, int], Violation],
) -> Finding | None:
    if edge.source in test_nodes or edge.target in test_nodes:
        return None
    source_layer = node_layers.get(edge.source)
    if source_layer is None:
        return None
    target_layer = node_layers.get(edge.target)
    if target_layer is not None:
        return _direct_layer_finding(edge, layers, source_layer, target_layer, flow)
    hit = _transitive_violation(edge.target, source_layer, outgoing, node_layers, memo)
    if hit is None:
        return None
    chain, reached_layer = hit
    chain_text = " -> ".join([edge.source, *chain])
    message = (
        f"layer '{layers[source_layer]}' transitively imports broader layer '{layers[reached_layer]}' ({chain_text}); "
        f"keep imports flowing one way down ({flow})"
    )
    return Finding(edge.source, edge.line, CHECK_ID, Severity.ERROR, message)


def layer_findings(
    edges: list[ImportEdge], checked: set[str], layers: tuple[str, ...], rel_paths: dict[str, str]
) -> list[Finding]:
    if not layers:
        return []
    nodes = {edge.source for edge in edges} | {edge.target for edge in edges}
    test_nodes = {node for node in nodes if is_test_path(PurePosixPath(node))}
    node_layers = {node: layer_index(rel_paths[node], layers) for node in nodes}
    outgoing = _outgoing_non_test(edges, test_nodes)
    flow = " -> ".join(layers)
    memo: dict[tuple[str, int], Violation] = {}
    checked_edges = [edge for edge in edges if edge.source in checked]
    findings = (
        _edge_layer_finding(edge, layers, flow, outgoing, node_layers, test_nodes, memo) for edge in checked_edges
    )
    return [finding for finding in findings if finding is not None]
