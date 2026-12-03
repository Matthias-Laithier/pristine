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
MIN_NESTED_PACKAGE_DEPTH = 2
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


def _is_local_package_import(source: str, target: str) -> bool:
    source_dir = PurePosixPath(source).parent
    if source_dir == PurePosixPath(".") or len(source_dir.parts) < MIN_NESTED_PACKAGE_DEPTH:
        return False
    source_dir_text = str(source_dir)
    target_dir_text = str(PurePosixPath(target).parent)
    return target_dir_text == source_dir_text or is_ancestor(source_dir_text, target_dir_text)


def _coupling_sets(edges: list[ImportEdge], barrels: set[str]) -> tuple[dict[str, set[str]], dict[str, set[str]]]:
    efferent: dict[str, set[str]] = defaultdict(set)
    afferent: dict[str, set[str]] = defaultdict(set)
    for edge in edges:
        if edge.source == edge.target:
            continue
        if is_test_path(PurePosixPath(edge.source)) or is_test_path(PurePosixPath(edge.target)):
            continue
        if not _is_local_package_import(edge.source, edge.target):
            efferent[edge.source].add(edge.target)
        if edge.source not in barrels:
            afferent[edge.target].add(edge.source)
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
    checked = set(paths)
    sources, edges = repository_import_graph(paths)
    barrels = {path for path, source in sources.items() if is_pure_barrel(path, source.text)}
    efferent, afferent = _coupling_sets(edges, barrels)
    findings: list[Finding] = []
    for path in sorted(checked):
        pure = PurePosixPath(path)
        if path not in sources or is_test_path(pure) or path in barrels or pure.name in COMPOSITION_ROOTS:
            continue
        findings.extend(_module_findings(path, efferent, afferent))
    return findings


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
