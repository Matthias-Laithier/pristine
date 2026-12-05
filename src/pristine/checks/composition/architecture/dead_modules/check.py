from collections import defaultdict, deque

from pristine.checks.composition.architecture.dead_modules.content_roots import (
    PYTHON_INIT,
    find_py_content_roots,
    is_test_str,
)
from pristine.checks.composition.architecture.dead_modules.entrypoint_roots import discover_fast_roots
from pristine.checks.definitions import PathCheck
from pristine.imports.barrels import SCRIPT_INDEX_NAMES, is_pure_barrel_source
from pristine.imports.edges import ImportEdge
from pristine.imports.repository import repository_import_graph
from pristine.reports.findings import Finding, Severity

CHECK_ID = "DEP-12"
DECLARATION_SUFFIXES = (".d.ts", ".d.mts", ".d.cts")
ZERO_MSG = "unreachable production module with zero importers; remove dead code or wire it from an entrypoint"
TEST_MSG = "module is only imported by tests and unreachable from production entrypoints; remove dead code or wire it"


def _parent_inits(path: str, inits: set[str]) -> list[str]:
    found: list[str] = []
    idx = path.rfind("/")
    while idx > 0:
        if (candidate := f"{path[:idx]}/{PYTHON_INIT}") in inits:
            found.append(candidate)
        idx = path.rfind("/", 0, idx)
    if PYTHON_INIT in inits:
        found.append(PYTHON_INIT)
    return found


def _expand_reachable(starts: set[str], outgoing: dict[str, set[str]], inits: set[str], reachable: set[str]) -> None:
    fresh = starts - reachable
    if not fresh:
        return
    reachable.update(fresh)
    queue = deque(fresh)
    while queue:
        cur = queue.popleft()
        unseen = outgoing.get(cur, set()) - reachable
        if inits and cur.endswith(".py"):
            unseen |= set(_parent_inits(cur, inits)) - reachable
        if unseen:
            reachable.update(unseen)
            queue.extend(unseen)


def _build_graph(edges: list[ImportEdge]) -> tuple[dict[str, set[str]], dict[str, set[str]]]:
    outgoing, importers = defaultdict[str, set[str]](set), defaultdict[str, set[str]](set)
    for edge in edges:
        if edge.source != edge.target:
            outgoing[edge.source].add(edge.target)
            importers[edge.target].add(edge.source)
    return outgoing, importers


def _unreachable_finding(
    path: str, incoming: set[str] | None, dir_tests: dict[str, bool], test_cache: dict[str, bool]
) -> Finding | None:
    if incoming is None or not incoming:
        return Finding(path, 1, CHECK_ID, Severity.WARNING, ZERO_MSG)
    for imp in incoming:
        is_t = test_cache[imp] if imp in test_cache else test_cache.setdefault(imp, is_test_str(imp, dir_tests))
        if not is_t:
            return None
    return Finding(path, 1, CHECK_ID, Severity.WARNING, TEST_MSG)


def _candidate_paths(paths: list[str], dir_tests: dict[str, bool], test_cache: dict[str, bool]) -> list[str]:
    candidates: list[str] = []
    for p in sorted(set(paths)):
        if p[p.rfind("/") + 1 :] in SCRIPT_INDEX_NAMES or p.lower().endswith(DECLARATION_SUFFIXES):
            continue
        is_t = test_cache[p] = is_test_str(p, dir_tests)
        if not is_t:
            candidates.append(p)
    return candidates


def check_dead_modules(paths: list[str]) -> list[Finding]:
    dir_tests, test_cache = dict[str, bool](), dict[str, bool]()
    if not (candidates := _candidate_paths(paths, dir_tests, test_cache)):
        return []
    sources, edges = repository_import_graph(paths)
    fast_roots, py_candidates = discover_fast_roots(paths, sources, dir_tests, has_edges=bool(edges))
    if not fast_roots and not py_candidates:
        return []
    outgoing, importers = _build_graph(edges)
    inits = {p for p in sources if p == PYTHON_INIT or p.endswith("/" + PYTHON_INIT)}
    reachable: set[str] = set()
    _expand_reachable(fast_roots, outgoing, inits, reachable)
    content_roots = find_py_content_roots([p for p in py_candidates if p not in reachable], sources)
    if not fast_roots and not content_roots:
        return []
    _expand_reachable(content_roots, outgoing, inits, reachable)
    return [
        f
        for p in candidates
        if p in sources
        and p not in reachable
        and (f := _unreachable_finding(p, importers.get(p), dir_tests, test_cache)) is not None
        and not (p[p.rfind("/") + 1 :] == PYTHON_INIT and is_pure_barrel_source(sources[p]))
    ]


CHECK = PathCheck(
    check_id=CHECK_ID,
    title="Unreachable Production Modules",
    summary=(
        "Production modules unreachable from discovered entrypoints (pyproject scripts/entry-points, "
        "package.json main/module/bin/exports, index.html scripts, standard entrypoint filenames/folders, "
        "__main__ guards, package root __init__.py with __all__, or contract.entrypoints) with zero importers "
        "or only test importers. Skips tests, pure barrels, and repositories with no discovered entrypoints."
    ),
    run=check_dead_modules,
)
