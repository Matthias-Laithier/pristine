import posixpath
from collections import defaultdict
from pathlib import PurePosixPath

from pristine.checks.composition.directory_direction import is_ancestor
from pristine.checks.definitions import PathCheck
from pristine.files.path_roles import (
    JEST_TEST_FOLDER,
    PYTEST_CONFTEST,
    TEST_FILE_NAME,
    holds_test_material,
    is_test_path,
)
from pristine.imports.barrels import SCRIPT_INDEX_NAMES, is_pure_barrel_source
from pristine.imports.edges import ImportEdge, SourceFile
from pristine.imports.repository import repository_import_graph
from pristine.reports.findings import Finding, Severity

CHECK_ID, PYTHON_INIT = "DEP-9", "__init__.py"
FAN_OUT_WARN, FAN_OUT_ERROR = 12, 20
HUB_MIN_CA, HUB_MIN_CE, HUB_MAX_INSTABILITY = 8, 5, 0.35
SKIP_BASENAMES = SCRIPT_INDEX_NAMES | frozenset(
    {"main.py", "app.py", "cli.py", "registry.py", "App.tsx", "index.tsx", "__main__.py", "routes.py", "router.ts"}
    | {"router.tsx"}
)


def _is_test_str(path: str, dir_cache: dict[str, bool]) -> bool:
    if "//" in path or path.endswith("/"):
        return is_test_path(PurePosixPath(path))
    slash = path.rfind("/")
    name = path[slash + 1 :] if slash >= 0 else path
    if name == PYTEST_CONFTEST or (("test" in name or ".spec." in name) and TEST_FILE_NAME.fullmatch(name) is not None):
        return True
    if slash <= 0:
        return False
    parent = path[:slash]
    if (cached := dir_cache.get(parent)) is not None:
        return cached
    result = any(holds_test_material(p) or p == JEST_TEST_FOLDER for p in parent.split("/") if p and p != ".")
    dir_cache[parent] = result
    return result


def _dir_of(path: str, cache: dict[str, str]) -> str:
    if (cached := cache.get(path)) is not None:
        return cached
    if "//" in path:
        directory = posixpath.dirname(path) or "."
    else:
        slash = path.rfind("/")
        directory = "." if slash < 0 else ("/" if slash == 0 else path[:slash])
    cache[path] = directory
    return directory


def _is_local_package_import(source_dir: str, target_dir: str) -> bool:
    if source_dir == "/" or "/" not in source_dir:
        return False
    if target_dir == source_dir:
        return True
    if "//" in source_dir or "//" in target_dir or source_dir.startswith("./") or target_dir.startswith("./"):
        return is_ancestor(source_dir, target_dir)
    return (
        len(target_dir) > len(source_dir) and target_dir[len(source_dir)] == "/" and target_dir.startswith(source_dir)
    )


def _cached_is_test(path: str, test_cache: dict[str, bool], dir_cache: dict[str, bool]) -> bool:
    if (cached := test_cache.get(path)) is not None:
        return cached
    result = _is_test_str(path, dir_cache)
    test_cache[path] = result
    return result


def _coupling_sets(
    edges: list[ImportEdge],
    candidate_set: set[str],
    test_cache: dict[str, bool],
    dir_test_cache: dict[str, bool],
) -> tuple[dict[str, set[str]], dict[str, set[str]], dict[str, set[str]]]:
    efferent: dict[str, set[str]] = defaultdict(set)
    afferent: dict[str, set[str]] = defaultdict(set)
    init_afferent: dict[str, set[str]] = defaultdict(set)
    dir_cache: dict[str, str] = {}
    for edge in edges:
        src, dst = edge.source, edge.target
        src_in, dst_in = src in candidate_set, dst in candidate_set
        if src == dst or (not src_in and not dst_in):
            continue
        if (not src_in and _cached_is_test(src, test_cache, dir_test_cache)) or (
            not dst_in and _cached_is_test(dst, test_cache, dir_test_cache)
        ):
            continue
        if src_in and not _is_local_package_import(_dir_of(src, dir_cache), _dir_of(dst, dir_cache)):
            efferent[src].add(dst)
        if not dst_in:
            continue
        src_name = src[src.rfind("/") + 1 :]
        if src_name == PYTHON_INIT:
            init_afferent[dst].add(src)
        elif src_name not in SCRIPT_INDEX_NAMES:
            afferent[dst].add(src)
    return efferent, afferent, init_afferent


def _is_py_barrel(path: str, sources: dict[str, SourceFile], cache: dict[str, bool]) -> bool:
    if (cached := cache.get(path)) is not None:
        return cached
    source = sources.get(path)
    result = source is not None and is_pure_barrel_source(source)
    cache[path] = result
    return result


def _hub_finding(
    path: str,
    ce: int,
    base_ca: int,
    init_imps: set[str] | None,
    sources: dict[str, SourceFile],
    barrel_cache: dict[str, bool],
) -> Finding | None:
    ca = base_ca + (
        sum(1 for imp in init_imps if not _is_py_barrel(imp, sources, barrel_cache)) if init_imps is not None else 0
    )
    if ca < HUB_MIN_CA or ce / (ca + ce) <= HUB_MAX_INSTABILITY:
        return None
    message = (
        f"unstable hub ({ca} importers, {ce} internal imports); "
        "extract stable contracts into a leaf module with minimal dependencies"
    )
    return Finding(path, 1, CHECK_ID, Severity.WARNING, message)


def _module_findings(
    path: str,
    efferent: dict[str, set[str]],
    afferent: dict[str, set[str]],
    init_afferent: dict[str, set[str]],
    sources: dict[str, SourceFile],
    barrel_cache: dict[str, bool],
) -> list[Finding]:
    ce, base_ca, init_imps = len(efferent.get(path, ())), len(afferent.get(path, ())), init_afferent.get(path)
    may_fan_out = ce > FAN_OUT_WARN
    may_hub = ce >= HUB_MIN_CE and base_ca + (len(init_imps) if init_imps is not None else 0) >= HUB_MIN_CA
    if not may_fan_out and not may_hub:
        return []
    if path[path.rfind("/") + 1 :] == PYTHON_INIT and _is_py_barrel(path, sources, barrel_cache):
        return []
    findings: list[Finding] = []
    if may_fan_out:
        severity = Severity.ERROR if ce > FAN_OUT_ERROR else Severity.WARNING
        message = (
            f"imports {ce} internal modules (target {FAN_OUT_WARN}, hard limit {FAN_OUT_ERROR}); "
            "split orchestration or introduce a facade"
        )
        findings.append(Finding(path, 1, CHECK_ID, severity, message))
    if may_hub and (hub := _hub_finding(path, ce, base_ca, init_imps, sources, barrel_cache)) is not None:
        findings.append(hub)
    return findings


def check_coupling_budgets(paths: list[str]) -> list[Finding]:
    dir_test_cache: dict[str, bool] = {}
    test_cache: dict[str, bool] = {}
    candidates: list[str] = []
    for path in set(paths):
        if path[path.rfind("/") + 1 :] in SKIP_BASENAMES:
            continue
        is_test = test_cache[path] = _is_test_str(path, dir_test_cache)
        if not is_test:
            candidates.append(path)
    if not candidates:
        return []
    candidates.sort()
    sources, edges = repository_import_graph(paths)
    active = [path for path in candidates if path in sources]
    if not active:
        return []
    efferent, afferent, init_afferent = _coupling_sets(edges, set(active), test_cache, dir_test_cache)
    barrel_cache: dict[str, bool] = {}
    return [
        finding
        for path in active
        for finding in _module_findings(path, efferent, afferent, init_afferent, sources, barrel_cache)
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
