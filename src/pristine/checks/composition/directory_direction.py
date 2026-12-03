from collections import defaultdict
from pathlib import PurePosixPath

from pristine.checks.definitions import PathCheck
from pristine.files.path_roles import is_test_path
from pristine.imports.cycles import cyclic_components, shortest_cycle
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


def _directory_edges(edges: list[ImportEdge]) -> tuple[dict[str, list[str]], dict[tuple[str, str], list[ImportEdge]]]:
    targets: dict[str, set[str]] = defaultdict(set)
    by_pair: dict[tuple[str, str], list[ImportEdge]] = defaultdict(list)
    for edge in edges:
        if is_test_path(PurePosixPath(edge.source)) or is_test_path(PurePosixPath(edge.target)):
            continue
        source_dir = str(PurePosixPath(edge.source).parent)
        target_dir = str(PurePosixPath(edge.target).parent)
        if source_dir == target_dir or is_ancestor(source_dir, target_dir) or is_ancestor(target_dir, source_dir):
            continue
        targets[source_dir].add(target_dir)
        by_pair[source_dir, target_dir].append(edge)
    return {directory: sorted(children) for directory, children in targets.items()}, by_pair


def _representative_edge(edges: list[ImportEdge], checked: set[str]) -> ImportEdge:
    ordered = sorted(edges, key=lambda edge: (edge.source not in checked, edge.source, edge.line, edge.target))
    return ordered[0]


def _component_start(
    component: set[str],
    checked_dirs: set[str],
    by_pair: dict[tuple[str, str], list[ImportEdge]],
    checked: set[str],
) -> str:
    in_checked = sorted(component & checked_dirs)
    direct = [
        directory
        for directory in in_checked
        if any(edge.source in checked for target in component for edge in by_pair.get((directory, target), ()))
    ]
    return direct[0] if direct else in_checked[0]


def check_directory_direction(paths: list[str]) -> list[Finding]:
    checked = set(paths)
    checked_dirs = {str(PurePosixPath(path).parent) for path in paths if not is_test_path(PurePosixPath(path))}
    _, edges = repository_import_graph(paths)
    graph, by_pair = _directory_edges(edges)
    findings: list[Finding] = []
    for component in sorted(cyclic_components(graph), key=min):
        if not component & checked_dirs:
            continue
        start = _component_start(component, checked_dirs, by_pair, checked)
        cycle = shortest_cycle(graph, component, start)
        edge = _representative_edge(by_pair[cycle[0], cycle[1]], checked)
        chain = " -> ".join(cycle)
        message = f"bidirectional directory dependency {chain} ({edge.source} imports {edge.target}); {DIRECTION_FIX}"
        findings.append(Finding(edge.source, edge.line, CHECK_ID, Severity.ERROR, message))
    return findings


CHECK = PathCheck(
    check_id=CHECK_ID,
    title="Unidirectional Directory Imports",
    summary=(
        "Mutual or cyclic import dependencies between non-ancestor directories in Python, JS, and TS. "
        "Catches cross-directory back-imports even when no single-file cycle exists. Tests are exempt."
    ),
    run=check_directory_direction,
)
