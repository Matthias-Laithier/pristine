import posixpath
from collections import defaultdict
from pathlib import PurePosixPath

from pristine.checks.composition.directory_direction import is_ancestor
from pristine.checks.definitions import PathCheck
from pristine.files.path_roles import is_test_path
from pristine.imports.barrels import is_pure_barrel
from pristine.imports.edges import ImportEdge
from pristine.imports.repository import repository_import_graph
from pristine.reports.findings import Finding, Severity

CHECK_ID = "DEP-9"
FAN_OUT_WARN = 12
FAN_OUT_ERROR = 20
HUB_MIN_CA = 8
HUB_MIN_CE = 5
HUB_MAX_INSTABILITY = 0.35
COMPOSITION_ROOTS = frozenset(
    {
        "main.py",
        "app.py",
        "cli.py",
        "registry.py",
        "App.tsx",
        "index.tsx",
        "__main__.py",
        "routes.py",
        "router.ts",
        "router.tsx",
    }
)


def _is_local_package_import(source_dir: str, target_dir: str) -> bool:
    if source_dir == "/" or "/" not in source_dir:
        return False
    return target_dir == source_dir or is_ancestor(source_dir, target_dir)


def _coupling_sets(edges: list[ImportEdge], barrels: set[str]) -> tuple[dict[str, set[str]], dict[str, set[str]]]:
    efferent: dict[str, set[str]] = defaultdict(set)
    afferent: dict[str, set[str]] = defaultdict(set)
    is_test_cache: dict[str, bool] = {}
    dir_cache: dict[str, str] = {}
    for edge in edges:
        src, dst = edge.source, edge.target
        if src == dst:
            continue
        if (src_test := is_test_cache.get(src)) is None:
            src_test = is_test_cache[src] = is_test_path(PurePosixPath(src))
        if src_test:
            continue
        if (dst_test := is_test_cache.get(dst)) is None:
            dst_test = is_test_cache[dst] = is_test_path(PurePosixPath(dst))
        if dst_test:
            continue
        source_dir = dir_cache.get(src) or dir_cache.setdefault(src, posixpath.dirname(src) or ".")
        target_dir = dir_cache.get(dst) or dir_cache.setdefault(dst, posixpath.dirname(dst) or ".")
        if not _is_local_package_import(source_dir, target_dir):
            efferent[src].add(dst)
        if src not in barrels:
            afferent[dst].add(src)
    return efferent, afferent


def _module_findings(path: str, efferent: dict[str, set[str]], afferent: dict[str, set[str]]) -> list[Finding]:
    ce = len(efferent.get(path, ()))
    ca = len(afferent.get(path, ()))
    findings: list[Finding] = []
    if ce > FAN_OUT_WARN:
        severity = Severity.ERROR if ce > FAN_OUT_ERROR else Severity.WARNING
        message = (
            f"imports {ce} internal modules (target {FAN_OUT_WARN}, hard limit {FAN_OUT_ERROR}); "
            "split orchestration or introduce a facade"
        )
        findings.append(Finding(path, 1, CHECK_ID, severity, message))
    if ca >= HUB_MIN_CA and ce >= HUB_MIN_CE and ce / (ca + ce) > HUB_MAX_INSTABILITY:
        message = (
            f"unstable hub ({ca} importers, {ce} internal imports); "
            "extract stable contracts into a leaf module with minimal dependencies"
        )
        findings.append(Finding(path, 1, CHECK_ID, Severity.WARNING, message))
    return findings


def check_coupling_budgets(paths: list[str]) -> list[Finding]:
    candidates = [
        path
        for path in sorted(set(paths))
        if posixpath.basename(path) not in COMPOSITION_ROOTS and not is_test_path(PurePosixPath(path))
    ]
    if not candidates:
        return []
    sources, edges = repository_import_graph(paths)
    barrels = {path for path, source in sources.items() if is_pure_barrel(path, source.text)}
    efferent, afferent = _coupling_sets(edges, barrels)
    return [
        finding
        for path in candidates
        if path in sources and path not in barrels
        for finding in _module_findings(path, efferent, afferent)
    ]


CHECK = PathCheck(
    check_id=CHECK_ID,
    title="Module Fan-Out and Unstable Hubs",
    summary=(
        "Measures per-module internal efferent coupling (Ce, excluding intra-package helpers in nested feature "
        "directories) and afferent coupling (Ca). Warns when Ce > 12, errors when Ce > 20, and warns on "
        "unstable hubs (Ca >= 8, Ce >= 5, Ce / (Ca + Ce) > 0.35). Skips tests, pure barrels, and composition roots."
    ),
    run=check_coupling_budgets,
)
