from collections import defaultdict
from pathlib import PurePosixPath

from pristine.checks.core.placement.directory_grouping import holds_generated_code, is_grouped_code
from pristine.checks.definitions import PathCheck
from pristine.imports.barrels import SCRIPT_INDEX_NAMES, is_pure_barrel

__all__ = ["CHECK", "CHECK_ID", "SCRIPT_INDEX_NAMES", "check_feature_cohesion", "is_pure_barrel"]
from pristine.imports.edges import ImportEdge
from pristine.imports.repository import repository_import_graph
from pristine.reports.findings import Finding, Severity

CHECK_ID = "STR-12"
MIN_CLUSTER_SIZE = 2
MIN_CLUSTERS = 2
ERROR_CLUSTERS = 3


def _global_graphs(edges: list[ImportEdge], barrels: set[str]) -> tuple[dict[str, set[str]], dict[str, set[str]]]:
    outgoing: dict[str, set[str]] = defaultdict(set)
    incoming: dict[str, set[str]] = defaultdict(set)
    for edge in edges:
        if edge.source != edge.target and edge.source not in barrels and edge.target not in barrels:
            outgoing[edge.source].add(edge.target)
            incoming[edge.target].add(edge.source)
    return outgoing, incoming


def _bfs_in_prefix(starts: list[str], graph: dict[str, set[str]], prefix: str) -> set[str]:
    seen = set(starts)
    pending = list(starts)
    while pending:
        current = pending.pop()
        next_nodes = [n for n in graph.get(current, ()) if n not in seen and (not prefix or n.startswith(prefix))]
        seen.update(next_nodes)
        pending.extend(next_nodes)
    return seen


def _active_neighbors(
    files: list[str], outgoing: dict[str, set[str]], incoming: dict[str, set[str]], directory: PurePosixPath
) -> dict[str, set[str]]:
    prefix = "" if directory == PurePosixPath(".") else f"{directory}/"
    active = _bfs_in_prefix(files, outgoing, prefix) & _bfs_in_prefix(files, incoming, prefix)
    neighbors: dict[str, set[str]] = defaultdict(set)
    for node in active:
        for target in outgoing[node] & active:
            neighbors[node].add(target)
            neighbors[target].add(node)
    return neighbors


def _walk_component(start: str, neighbors: dict[str, set[str]], seen: set[str], direct: set[str]) -> list[str]:
    component: list[str] = []
    pending = [start]
    seen.add(start)
    while pending:
        current = pending.pop()
        if current in direct:
            component.append(current)
        next_nodes = neighbors[current] - seen
        seen.update(next_nodes)
        pending.extend(next_nodes)
    return sorted(component)


def _connected_clusters(files: list[str], neighbors: dict[str, set[str]]) -> list[list[str]]:
    direct = set(files)
    seen: set[str] = set()
    clusters: list[list[str]] = []
    for file in sorted(files):
        if file in seen:
            continue
        component = _walk_component(file, neighbors, seen, direct)
        if len(component) >= MIN_CLUSTER_SIZE:
            clusters.append(component)
    return clusters


def _format_clusters(clusters: list[list[str]]) -> str:
    groups = [f"({', '.join(PurePosixPath(path).name for path in cluster)})" for cluster in clusters]
    return ", ".join(groups)


def _directory_finding(
    directory: PurePosixPath,
    files: list[str],
    outgoing: dict[str, set[str]],
    incoming: dict[str, set[str]],
    checked: set[str],
) -> Finding | None:
    checked_files = [path for path in files if path in checked]
    if (
        not checked_files
        or len(files) < MIN_CLUSTER_SIZE * MIN_CLUSTERS
        or holds_generated_code([PurePosixPath(path) for path in files])
    ):
        return None
    clusters = _connected_clusters(files, _active_neighbors(files, outgoing, incoming, directory))
    if len(clusters) < MIN_CLUSTERS:
        return None
    reported = min(checked_files)
    severity = Severity.ERROR if len(clusters) >= ERROR_CLUSTERS else Severity.WARNING
    message = (
        f"directory '{directory}' holds {len(clusters)} disconnected feature groups "
        f"{_format_clusters(clusters)}; move each feature into its own subdirectory"
    )
    return Finding(reported, 1, CHECK_ID, severity, message)


def check_feature_cohesion(paths: list[str]) -> list[Finding]:
    checked = set(paths)
    sources, edges = repository_import_graph(paths)
    barrels = {path for path, source in sources.items() if is_pure_barrel(path, source.text)}
    checked_dirs = {
        PurePosixPath(path).parent
        for path in checked
        if path in sources and path not in barrels and is_grouped_code(PurePosixPath(path))
    }
    outgoing, incoming = _global_graphs(edges, barrels)
    by_dir: dict[PurePosixPath, list[str]] = defaultdict(list)
    for path in sources:
        pure = PurePosixPath(path)
        if pure.parent in checked_dirs and is_grouped_code(pure) and path not in barrels:
            by_dir[pure.parent].append(path)
    findings = (
        _directory_finding(directory, files, outgoing, incoming, checked) for directory, files in sorted(by_dir.items())
    )
    return [finding for finding in findings if finding is not None]


CHECK = PathCheck(
    check_id=CHECK_ID,
    title="Mixed Features in Directory",
    summary=(
        "Non-exempt directories holding two or more disconnected multi-file import clusters (excluding pure "
        "barrel re-export files), proving separate features live flat in the same folder. Warning for 2 groups, "
        "error for 3 or more."
    ),
    run=check_feature_cohesion,
)
