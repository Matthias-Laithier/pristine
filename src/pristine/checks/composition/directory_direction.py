from collections import defaultdict, deque
from collections.abc import Iterable
from pathlib import PurePosixPath

from pristine.checks.definitions import PathCheck
from pristine.files.path_roles import PYTEST_CONFTEST, TEST_FILE_NAME, holds_test_material, is_test_path
from pristine.imports.barrels import SCRIPT_INDEX_NAMES, is_pure_barrel_source
from pristine.imports.cycles import cyclic_components, shortest_cycle, trace_back
from pristine.imports.edges import ImportEdge
from pristine.imports.repository import repository_import_graph
from pristine.reports.findings import Finding, Severity

CHECK_ID = "DEP-6"
DIRECTION_FIX = "keep imports flowing one way from broader modules to more specific ones; extract shared contracts into a lower-level directory or invert one dependency through an interface"


def is_ancestor(first: str, second: str) -> bool:
    if "//" in first or "//" in second or first.startswith("./") or second.startswith("./"):
        first_parts, second_parts = PurePosixPath(first).parts, PurePosixPath(second).parts
        return len(first_parts) < len(second_parts) and second_parts[: len(first_parts)] == first_parts
    a = "/" if first == "/" else first.rstrip("/")
    b = "/" if second == "/" else second.rstrip("/")
    if a in {"", "."}:
        return b not in {"", "."}
    if a == "/":
        return len(b) > 1 and b[0] == "/"
    return len(b) > len(a) and b[len(a)] == "/" and b.startswith(a)


def _test_directory(directory: str) -> bool:
    return any(holds_test_material(p) for p in directory.split("/"))


def _production_dirs(paths: Iterable[str], barrels: set[str]) -> dict[str, str]:
    tests, result = dict[str, bool](), dict[str, str]()
    for path in paths:
        directory, slash, name = path.rpartition("/")
        if (not name or name == ".") and is_test_path(PurePosixPath(path)):
            continue
        if name == PYTEST_CONFTEST or (("test" in name or ".spec." in name) and TEST_FILE_NAME.fullmatch(name)):
            continue
        if directory not in tests:
            tests[directory] = _test_directory(directory)
        if tests[directory]:
            continue
        result[path] = directory.rstrip("/") or (directory + slash) or "."
        if name in SCRIPT_INDEX_NAMES:
            barrels.add(path)
    return result


def _partition_edges(
    edges: list[ImportEdge], directories: dict[str, str]
) -> tuple[
    dict[str, list[str]],
    dict[tuple[str, str], list[ImportEdge]],
    dict[tuple[str, str], list[ImportEdge]],
    dict[str, set[str]],
]:
    targets, by_pair = defaultdict[str, list[str]](list), dict[tuple[str, str], list[ImportEdge]]()
    ancestor_pairs, same_dir = defaultdict[tuple[str, str], list[ImportEdge]](list), defaultdict[str, set[str]](set)
    cross_dir = defaultdict[str, defaultdict[str, list[ImportEdge]]](lambda: defaultdict(list))
    for edge in edges:
        src, dst = edge.source, edge.target
        if (source_dir := directories.get(src)) is None or (target_dir := directories.get(dst)) is None:
            continue
        if source_dir == target_dir:
            same_dir[src].add(dst)
        else:
            cross_dir[source_dir][target_dir].append(edge)
    for src, dst, pair in ((s, t, p) for s, targets in cross_dir.items() for t, p in targets.items()):
        if is_ancestor(src, dst) or is_ancestor(dst, src):
            ancestor_pairs[src, dst] = pair
        else:
            targets[src].append(dst)
            by_pair[src, dst] = pair
    return {d: sorted(children) for d, children in targets.items()}, by_pair, ancestor_pairs, same_dir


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


def _representative_edge(edges: list[ImportEdge], checked: set[str]) -> ImportEdge | None:
    checked_edges = [edge for edge in edges if edge.source in checked]
    return min(checked_edges, key=lambda edge: (edge.source, edge.line, edge.target)) if checked_edges else None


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
    pairs = ((src, dst) for src in sorted(component) for dst in graph[src] if dst in component)
    first = next((pair for pair in pairs if any(edge.source in checked for edge in by_pair[pair])), None)
    if first is None:
        return None
    cycle = shortest_cycle(graph, component, first[0])
    for idx in range(len(cycle) - 1):
        if (edge := _representative_edge(by_pair[cycle[idx], cycle[idx + 1]], checked)) is not None:
            return _cycle_message([*cycle[idx:-1], *cycle[:idx], cycle[idx]] if idx else cycle, edge)
    src, dst = first
    edge = _representative_edge(by_pair[first], checked)
    return None if edge is None else _cycle_message([src, *_shortest_path(graph, component, dst, src)], edge)


def _cycle_message(cycle: list[str], witness: ImportEdge) -> Finding:
    chain = " -> ".join(cycle)
    message = f"bidirectional directory dependency {chain} ({witness.source} imports {witness.target}); {DIRECTION_FIX}"
    return Finding(witness.source, witness.line, CHECK_ID, Severity.ERROR, message)


def _ancestor_pair_finding(
    parent_dir: str,
    child_dir: str,
    pairs: dict[tuple[str, str], list[ImportEdge]],
    same_dir: dict[str, set[str]],
    checked: set[str],
) -> Finding | None:
    down, up = pairs[parent_dir, child_dir], pairs[child_dir, parent_dir]
    parent_out, parent_in = {edge.source for edge in down}, {edge.target for edge in up}
    if parent_out.isdisjoint(parent_in) and not _reaches_any(parent_in, parent_out, same_dir):
        return None
    if (edge := _representative_edge([*down, *up], checked)) is None:
        return None
    message = (
        f"bidirectional parent-child directory dependency {parent_dir} <-> {child_dir} "
        f"({edge.source} imports {edge.target}); {DIRECTION_FIX}"
    )
    return Finding(edge.source, edge.line, CHECK_ID, Severity.ERROR, message)


def check_directory_direction(paths: list[str]) -> list[Finding]:
    barrels: set[str] = set()
    if not (directories := _production_dirs(paths, barrels)):
        return []
    checked, checked_dirs = set(paths), set(directories.values())
    sources, edges = repository_import_graph(paths)
    directories.update(_production_dirs(sources.keys() - checked, barrels))
    if candidates := {p for p in sources if p in directories and p.endswith("__init__.py")}:
        used = {p for e in edges for p in (e.source, e.target) if p in candidates}
        barrels.update(p for p in used if is_pure_barrel_source(sources[p]))
    graph, by_pair, ancestor_pairs, same_dir = _partition_edges(
        edges, {p: d for p, d in directories.items() if p not in barrels}
    )
    findings = [
        finding
        for component in sorted(cyclic_components(graph), key=min)
        if component & checked_dirs and (finding := _cycle_finding(component, graph, by_pair, checked)) is not None
    ]
    ancestor_findings = [
        finding
        for parent_dir, child_dir in sorted(ancestor_pairs)
        if (child_dir, parent_dir) in ancestor_pairs
        and is_ancestor(parent_dir, child_dir)
        and (parent_dir in checked_dirs or child_dir in checked_dirs)
        and (finding := _ancestor_pair_finding(parent_dir, child_dir, ancestor_pairs, same_dir, checked)) is not None
    ]
    return findings + ancestor_findings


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
