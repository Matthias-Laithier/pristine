from collections import defaultdict

from pristine.checks.composition.architecture.dead_modules.content_roots import (
    PYTHON_INIT,
    find_py_content_roots,
    is_test_str,
)
from pristine.checks.composition.architecture.dead_modules.entrypoint_roots import discover_fast_roots
from pristine.checks.composition.architecture.dead_modules.islands import dead_island_members
from pristine.checks.definitions import PathCheck
from pristine.imports.barrels import SCRIPT_INDEX_NAMES, is_pure_barrel_source
from pristine.imports.edges import ImportEdge
from pristine.imports.repository.graph import repository_import_graph
from pristine.reports.findings import Finding, Severity

CHECK_ID = "DEP-12"
DECLARATION_SUFFIXES = (".d.ts", ".d.mts", ".d.cts")
ZERO_MSG = "unreachable production module with zero importers; remove dead code or wire it from an entrypoint"
TEST_MSG = "module is only imported by tests and unreachable from production entrypoints; remove dead code or wire it"
ISLAND_MSG = "module belongs to an unreachable dead import island ({}); remove dead code or wire it from an entrypoint"


def _dir_parent_inits(directory: str, inits: set[str], cache: dict[str, tuple[str, ...]]) -> tuple[str, ...]:
    if (cached := cache.get(directory)) is not None:
        return cached
    found, cur = list[str](), directory
    while cur:
        if (candidate := f"{cur}/{PYTHON_INIT}") in inits:
            found.append(candidate)
        cur = cur[:idx] if (idx := cur.rfind("/")) > 0 else ""
    if PYTHON_INIT in inits:
        found.append(PYTHON_INIT)
    cache[directory] = result = tuple(found)
    return result


def _enqueue(targets: list[str] | tuple[str, ...], reachable: set[str], pending: list[str]) -> None:
    reach_add, pend_app = reachable.add, pending.append
    for nxt in targets:
        if nxt not in reachable:
            reach_add(nxt)
            pend_app(nxt)


def _expand_reachable(
    starts: set[str],
    outgoing: dict[str, list[str]],
    inits: set[str],
    reachable: set[str],
    dir_inits: dict[str, tuple[str, ...]],
) -> None:
    fresh = starts - reachable
    if not fresh:
        return
    reachable.update(fresh)
    pending, out_get, has_inits = list(fresh), outgoing.get, bool(inits)
    while pending:
        cur = pending.pop()
        if (nbrs := out_get(cur)) is not None:
            _enqueue(nbrs, reachable, pending)
        if has_inits and cur.endswith(".py"):
            slash = cur.rfind("/")
            _enqueue(_dir_parent_inits(cur[:slash] if slash > 0 else "", inits, dir_inits), reachable, pending)


def _build_outgoing(edges: list[ImportEdge]) -> dict[str, list[str]]:
    outgoing: dict[str, list[str]] = defaultdict(list)
    for edge in edges:
        if edge.source != edge.target:
            outgoing[edge.source].append(edge.target)
    return outgoing


def _importer_status(
    edges: list[ImportEdge], targets: set[str], dir_tests: dict[str, bool], test_cache: dict[str, bool]
) -> tuple[set[str], dict[str, set[str]]]:
    has_any, prod_importers = set[str](), defaultdict[str, set[str]](set)
    for edge in edges:
        dst = edge.target
        if dst not in targets or edge.source == dst:
            continue
        has_any.add(dst)
        src = edge.source
        is_t = test_cache[src] if src in test_cache else test_cache.setdefault(src, is_test_str(src, dir_tests))
        if not is_t:
            prod_importers[dst].add(src)
    return has_any, prod_importers


def _candidate_paths(paths: set[str], dir_tests: dict[str, bool], test_cache: dict[str, bool]) -> set[str]:
    candidates: set[str] = set()
    for p in paths:
        name = p[p.rfind("/") + 1 :]
        if name in SCRIPT_INDEX_NAMES or name.lower().endswith(DECLARATION_SUFFIXES):
            continue
        is_test = test_cache[p] = is_test_str(p, dir_tests)
        if not is_test:
            candidates.add(p)
    return candidates


def check_dead_modules(paths: list[str]) -> list[Finding]:
    if not paths:
        return []
    sources, edges = repository_import_graph(paths)
    dir_tests, test_cache = dict[str, bool](), dict[str, bool]()
    fast_roots, py_candidates = discover_fast_roots(paths, sources, dir_tests, has_edges=bool(edges))
    if not fast_roots and not py_candidates:
        return []
    outgoing = _build_outgoing(edges)
    inits = {p for p in sources if p == PYTHON_INIT or p.endswith("/" + PYTHON_INIT)}
    reachable, dir_inits = set[str](), dict[str, tuple[str, ...]]()
    _expand_reachable(fast_roots, outgoing, inits, reachable, dir_inits)
    content_roots = find_py_content_roots([p for p in py_candidates if p not in reachable], sources)
    if not fast_roots and not content_roots:
        return []
    _expand_reachable(content_roots, outgoing, inits, reachable, dir_inits)
    if not (unreached := _candidate_paths(sources.keys() & (set(paths) - reachable), dir_tests, test_cache)):
        return []
    has_any, prod_importers = _importer_status(edges, unreached, dir_tests, test_cache)
    islands = dead_island_members(unreached, edges, prod_importers)
    findings: list[Finding] = []
    for p in sorted(unreached):
        if (p == PYTHON_INIT or p.endswith("/" + PYTHON_INIT)) and is_pure_barrel_source(sources[p]):
            continue
        if p in islands:
            findings.append(Finding(p, 1, CHECK_ID, Severity.WARNING, ISLAND_MSG.format(islands[p])))
        elif p not in prod_importers:
            findings.append(Finding(p, 1, CHECK_ID, Severity.WARNING, TEST_MSG if p in has_any else ZERO_MSG))
    return findings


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
