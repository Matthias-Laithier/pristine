import ast
from collections import defaultdict
from pathlib import PurePosixPath

from pristine.checks.core.placement.directory_grouping.layout import holds_generated_code, is_grouped_code
from pristine.checks.definitions import PathCheck
from pristine.imports.edges import ImportEdge
from pristine.imports.repository import repository_import_graph
from pristine.reports.findings import Finding, Severity

CHECK_ID = "STR-12"
MIN_CLUSTER_SIZE = 2
MIN_CLUSTERS = 2
ERROR_CLUSTERS = 3
SCRIPT_INDEX_NAMES = frozenset(
    {"index.ts", "index.tsx", "index.js", "index.jsx", "index.mts", "index.cts", "index.mjs", "index.cjs"}
)


def _is_all_assignment(statement: ast.stmt) -> bool:
    if not isinstance(statement, ast.Assign) or len(statement.targets) != 1:
        return False
    target = statement.targets[0]
    return isinstance(target, ast.Name) and target.id == "__all__"


def _is_docstring(statement: ast.stmt) -> bool:
    return (
        isinstance(statement, ast.Expr)
        and isinstance(statement.value, ast.Constant)
        and isinstance(statement.value.value, str)
    )


def _is_python_barrel(text: str) -> bool:
    try:
        module = ast.parse(text)
    except SyntaxError:
        return False
    return all(
        isinstance(statement, (ast.Import, ast.ImportFrom)) or _is_all_assignment(statement) or _is_docstring(statement)
        for statement in module.body
    )


def is_pure_barrel(path: str, text: str) -> bool:
    name = PurePosixPath(path).name
    if name in SCRIPT_INDEX_NAMES:
        return True
    return name == "__init__.py" and _is_python_barrel(text)


def _in_subtree(path: str, directory: PurePosixPath) -> bool:
    parent = PurePosixPath(path).parent
    if directory == PurePosixPath("."):
        return True
    return parent == directory or directory in parent.parents


def _directed_subtree_graph(
    edges: list[ImportEdge], directory: PurePosixPath, barrels: set[str]
) -> dict[str, set[str]]:
    outgoing: dict[str, set[str]] = defaultdict(set)
    for edge in edges:
        if edge.source == edge.target or edge.source in barrels or edge.target in barrels:
            continue
        if _in_subtree(edge.source, directory) and _in_subtree(edge.target, directory):
            outgoing[edge.source].add(edge.target)
    return outgoing


def _reachable_direct(start: str, outgoing: dict[str, set[str]], direct: set[str]) -> set[str]:
    seen = {start}
    pending = list(outgoing[start])
    reached: set[str] = set()
    while pending:
        current = pending.pop()
        if current in seen:
            continue
        seen.add(current)
        if current in direct:
            reached.add(current)
        pending.extend(outgoing[current] - seen)
    return reached


def _direct_neighbors(
    files: list[str], edges: list[ImportEdge], directory: PurePosixPath, barrels: set[str]
) -> dict[str, set[str]]:
    direct = set(files)
    outgoing = _directed_subtree_graph(edges, directory, barrels)
    neighbors: dict[str, set[str]] = defaultdict(set)
    for file in files:
        for target in _reachable_direct(file, outgoing, direct):
            neighbors[file].add(target)
            neighbors[target].add(file)
    return neighbors


def _walk_component(start: str, neighbors: dict[str, set[str]], seen: set[str]) -> list[str]:
    component: list[str] = []
    pending = [start]
    while pending:
        current = pending.pop()
        if current in seen:
            continue
        seen.add(current)
        component.append(current)
        pending.extend(sorted(neighbors[current] - seen))
    return sorted(component)


def _connected_clusters(files: list[str], neighbors: dict[str, set[str]]) -> list[list[str]]:
    seen: set[str] = set()
    clusters: list[list[str]] = []
    for file in sorted(files):
        if file in seen:
            continue
        component = _walk_component(file, neighbors, seen)
        if len(component) >= MIN_CLUSTER_SIZE:
            clusters.append(component)
    return clusters


def _format_clusters(clusters: list[list[str]]) -> str:
    groups = [f"({', '.join(PurePosixPath(path).name for path in cluster)})" for cluster in clusters]
    return ", ".join(groups)


def _directory_finding(
    directory: PurePosixPath, files: list[str], edges: list[ImportEdge], barrels: set[str], checked: set[str]
) -> Finding | None:
    if holds_generated_code([PurePosixPath(path) for path in files]):
        return None
    clusters = _connected_clusters(files, _direct_neighbors(files, edges, directory, barrels))
    if len(clusters) < MIN_CLUSTERS:
        return None
    reported = min((path for path in files if path in checked), default=min(files))
    severity = Severity.ERROR if len(clusters) >= ERROR_CLUSTERS else Severity.WARNING
    message = (
        f"directory '{directory}' holds {len(clusters)} disconnected feature groups "
        f"{_format_clusters(clusters)}; move each feature into its own subdirectory"
    )
    return Finding(reported, 1, CHECK_ID, severity, message)


def check_feature_cohesion(paths: list[str]) -> list[Finding]:
    checked = set(paths)
    checked_dirs = {PurePosixPath(path).parent for path in paths}
    sources, edges = repository_import_graph(paths)
    barrels = {path for path, source in sources.items() if is_pure_barrel(path, source.text)}
    by_dir: dict[PurePosixPath, list[str]] = defaultdict(list)
    for path in sources:
        pure = PurePosixPath(path)
        if pure.parent in checked_dirs and is_grouped_code(pure) and path not in barrels:
            by_dir[pure.parent].append(path)
    findings = (
        _directory_finding(directory, files, edges, barrels, checked) for directory, files in sorted(by_dir.items())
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
