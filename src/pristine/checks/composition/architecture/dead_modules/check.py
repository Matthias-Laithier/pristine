import posixpath
from collections import defaultdict, deque
from pathlib import PurePosixPath

from pristine.checks.composition.architecture.dead_modules.entrypoint_roots import (
    PYTHON_INIT,
    discover_entrypoint_roots,
)
from pristine.checks.definitions import PathCheck
from pristine.files.path_roles import is_test_path
from pristine.imports.barrels import is_pure_barrel_source
from pristine.imports.edges import ImportEdge, SourceFile
from pristine.imports.repository import repository_import_graph
from pristine.reports.findings import Finding, Severity

CHECK_ID = "DEP-12"
DECLARATION_SUFFIXES = (".d.ts", ".d.mts", ".d.cts")
ZERO_MSG = "unreachable production module with zero importers; remove dead code or wire it from an entrypoint"
TEST_MSG = "module is only imported by tests and unreachable from production entrypoints; remove dead code or wire it"


def _parent_inits(path: str, sources: dict[str, SourceFile]) -> list[str]:
    inits: list[str] = []
    cur = posixpath.dirname(path)
    while cur and cur != "/":
        candidate = f"{cur}/{PYTHON_INIT}"
        if candidate in sources:
            inits.append(candidate)
        nxt = posixpath.dirname(cur)
        if nxt == cur:
            break
        cur = nxt
    if PYTHON_INIT in sources:
        inits.append(PYTHON_INIT)
    return inits


def _reachability(
    roots: set[str], sources: dict[str, SourceFile], edges: list[ImportEdge]
) -> tuple[set[str], dict[str, set[str]]]:
    outgoing, importers = defaultdict[str, set[str]](set), defaultdict[str, set[str]](set)
    for edge in edges:
        if edge.source != edge.target:
            outgoing[edge.source].add(edge.target)
            importers[edge.target].add(edge.source)
    reachable, queue = set(roots), deque(roots)
    while queue:
        cur = queue.popleft()
        extra = set(_parent_inits(cur, sources)) if cur.endswith(".py") else set()
        unseen = (outgoing.get(cur, set()) | extra) - reachable
        reachable.update(unseen)
        queue.extend(unseen)
    return reachable, importers


def _unreachable_finding(path: str, incoming: set[str]) -> Finding | None:
    if not incoming:
        return Finding(path, 1, CHECK_ID, Severity.WARNING, ZERO_MSG)
    return (
        Finding(path, 1, CHECK_ID, Severity.WARNING, TEST_MSG)
        if all(is_test_path(PurePosixPath(i)) for i in incoming)
        else None
    )


def check_dead_modules(paths: list[str]) -> list[Finding]:
    candidates = [
        p
        for p in sorted(set(paths))
        if not p.lower().endswith(DECLARATION_SUFFIXES) and not is_test_path(PurePosixPath(p))
    ]
    if not candidates:
        return []
    sources, edges = repository_import_graph(paths)
    if not (roots := discover_entrypoint_roots(paths, sources, has_edges=bool(edges))):
        return []
    reachable, importers = _reachability(roots, sources, edges)
    return [
        f
        for p in candidates
        if p in sources
        and p not in reachable
        and not is_pure_barrel_source(sources[p])
        and (f := _unreachable_finding(p, importers.get(p, set())))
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
