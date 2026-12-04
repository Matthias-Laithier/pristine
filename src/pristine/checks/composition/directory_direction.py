from collections import defaultdict, deque
from pathlib import PurePosixPath

from pristine.checks.definitions import PathCheck
from pristine.files.path_roles import is_test_path
from pristine.imports.barrels import is_pure_barrel
from pristine.imports.cycles import cyclic_components, shortest_cycle, trace_back
from pristine.imports.edges import ImportEdge
from pristine.imports.repository import repository_import_graph
from pristine.reports.findings import Finding, Severity

CHECK_ID = "DEP-6"
DIRECTION_FIX = (
    "keep imports flowing one way from broader modules to more specific ones; extract shared contracts into "
    "a lower-level directory or invert one dependency through an interface"
)


def is_ancestor(first: str, second: str) -> bool:
    first_parts = PurePosixPath(first).parts
    second_parts = PurePosixPath(second).parts
    if first_parts == (".",):
        return second_parts != (".",)
    return len(first_parts) < len(second_parts) and second_parts[: len(first_parts)] == first_parts


def _directory_edges(
    edges: list[ImportEdge], barrels: set[str]
) -> tuple[dict[str, list[str]], dict[tuple[str, str], list[ImportEdge]]]:
    targets: dict[str, set[str]] = defaultdict(set)
    by_pair: dict[tuple[str, str], list[ImportEdge]] = defaultdict(list)
    for edge in edges:
        if edge.source in barrels or edge.target in barrels:
            continue
        if is_test_path(PurePosixPath(edge.source)) or is_test_path(PurePosixPath(edge.target)):
            continue
        source_dir = str(PurePosixPath(edge.source).parent)
        target_dir = str(PurePosixPath(edge.target).parent)
        if source_dir == target_dir or is_ancestor(source_dir, target_dir) or is_ancestor(target_dir, source_dir):
            continue
        targets[source_dir].add(target_dir)
        by_pair[source_dir, target_dir].append(edge)
    return {directory: sorted(children) for directory, children in targets.items()}, by_pair


def _ancestor_edges(
    edges: list[ImportEdge], barrels: set[str]
) -> tuple[dict[tuple[str, str], list[ImportEdge]], dict[str, set[str]]]:
    pairs: dict[tuple[str, str], list[ImportEdge]] = defaultdict(list)
    same_dir: dict[str, set[str]] = defaultdict(set)
    for edge in edges:
        if edge.source in barrels or edge.target in barrels:
            continue
        if is_test_path(PurePosixPath(edge.source)) or is_test_path(PurePosixPath(edge.target)):
            continue
        source_dir = str(PurePosixPath(edge.source).parent)
        target_dir = str(PurePosixPath(edge.target).parent)
        if source_dir == target_dir:
            same_dir[edge.source].add(edge.target)
        elif is_ancestor(source_dir, target_dir) or is_ancestor(target_dir, source_dir):
            pairs[source_dir, target_dir].append(edge)
    return pairs, same_dir


def _reaches_any(starts: set[str], goals: set[str], outgoing: dict[str, set[str]]) -> bool:
    seen: set[str] = set()
    pending = list(starts)
    while pending:
        current = pending.pop()
        if current in seen:
            continue
        seen.add(current)
        next_nodes = outgoing.get(current, set())
        if not next_nodes.isdisjoint(goals):
            return True
        pending.extend(next_nodes - seen)
    return False


def _has_parent_child_cycle(parent_out: set[str], parent_in: set[str], same_dir: dict[str, set[str]]) -> bool:
    return not parent_out.isdisjoint(parent_in) or _reaches_any(parent_in, parent_out, same_dir)


def _representative_edge(edges: list[ImportEdge], checked: set[str]) -> ImportEdge | None:
    checked_edges = [edge for edge in edges if edge.source in checked]
    if not checked_edges:
        return None
    return min(checked_edges, key=lambda edge: (edge.source, edge.line, edge.target))


def _shortest_path(graph: dict[str, list[str]], component: set[str], start: str, goal: str) -> list[str]:
    parents: dict[str, str] = {}
    queue = deque([start])
    while queue:
        node = queue.popleft()
        if node == goal:
            return trace_back(parents, node, start)
        fresh = [nxt for nxt in graph.get(node, ()) if nxt in component and nxt != start and nxt not in parents]
        parents.update((nxt, node) for nxt in fresh)
        queue.extend(fresh)
    return [start, goal]


def _cycle_finding(
    component: set[str],
    graph: dict[str, list[str]],
    by_pair: dict[tuple[str, str], list[ImportEdge]],
    checked: set[str],
) -> Finding | None:
    checked_pairs = [
        (src, dst)
        for src in sorted(component)
        for dst in graph.get(src, ())
        if dst in component and any(edge.source in checked for edge in by_pair.get((src, dst), ()))
    ]
    if not checked_pairs:
        return None
    cycle = shortest_cycle(graph, component, checked_pairs[0][0])
    chosen: tuple[list[str], ImportEdge] | None = None
    for idx in range(len(cycle) - 1):
        if (edge := _representative_edge(by_pair[cycle[idx], cycle[idx + 1]], checked)) is not None:
            rotated = [*cycle[idx:-1], *cycle[:idx], cycle[idx]] if idx else cycle
            chosen = (rotated, edge)
            break
    if chosen is None:
        src, dst = checked_pairs[0]
        edge = _representative_edge(by_pair[src, dst], checked)
        if edge is None:
            return None
        chosen = ([src, *_shortest_path(graph, component, dst, src)], edge)
    chain, witness = " -> ".join(chosen[0]), chosen[1]
    message = f"bidirectional directory dependency {chain} ({witness.source} imports {witness.target}); {DIRECTION_FIX}"
    return Finding(witness.source, witness.line, CHECK_ID, Severity.ERROR, message)


def _ancestor_pair_finding(
    parent_dir: str,
    child_dir: str,
    pairs: dict[tuple[str, str], list[ImportEdge]],
    same_dir: dict[str, set[str]],
    checked: set[str],
) -> Finding | None:
    down = pairs[parent_dir, child_dir]
    up = pairs[child_dir, parent_dir]
    if not _has_parent_child_cycle({edge.source for edge in down}, {edge.target for edge in up}, same_dir):
        return None
    edge = _representative_edge([*down, *up], checked)
    if edge is None:
        return None
    message = (
        f"bidirectional parent-child directory dependency {parent_dir} <-> {child_dir} "
        f"({edge.source} imports {edge.target}); {DIRECTION_FIX}"
    )
    return Finding(edge.source, edge.line, CHECK_ID, Severity.ERROR, message)


def _ancestor_findings(
    edges: list[ImportEdge], barrels: set[str], checked: set[str], checked_dirs: set[str]
) -> list[Finding]:
    pairs, same_dir = _ancestor_edges(edges, barrels)
    candidates = [
        (parent_dir, child_dir)
        for parent_dir, child_dir in sorted(pairs)
        if is_ancestor(parent_dir, child_dir)
        and (child_dir, parent_dir) in pairs
        and (parent_dir in checked_dirs or child_dir in checked_dirs)
    ]
    findings = (
        _ancestor_pair_finding(parent_dir, child_dir, pairs, same_dir, checked) for parent_dir, child_dir in candidates
    )
    return [finding for finding in findings if finding is not None]


def check_directory_direction(paths: list[str]) -> list[Finding]:
    checked = set(paths)
    checked_dirs = {str(PurePosixPath(path).parent) for path in paths if not is_test_path(PurePosixPath(path))}
    sources, edges = repository_import_graph(paths)
    barrels = {path for path, source in sources.items() if is_pure_barrel(path, source.text)}
    graph, by_pair = _directory_edges(edges, barrels)
    findings = [
        finding
        for component in sorted(cyclic_components(graph), key=min)
        if component & checked_dirs and (finding := _cycle_finding(component, graph, by_pair, checked)) is not None
    ]
    return [*findings, *_ancestor_findings(edges, barrels, checked, checked_dirs)]


CHECK = PathCheck(
    check_id=CHECK_ID,
    title="Unidirectional Directory Imports",
    summary=(
        "Mutual or cyclic import dependencies between non-ancestor directories and bidirectional parent-child "
        "directory coupling in Python, JS, and TS (excluding pure barrels and acyclic top-down layered flows). "
        "Catches cross-directory back-imports even when no single-file cycle exists. Tests are exempt."
    ),
    run=check_directory_direction,
)
