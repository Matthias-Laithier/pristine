from collections import defaultdict

from pristine.checks.composition.architecture.fullstack_parity.file_facts import (
    FileStats,
    fetch_calls,
    is_script,
    open_cache,
    python_facts,
)
from pristine.checks.composition.architecture.fullstack_parity.python_facts import (
    PyFacts,
    file_router_prefix,
    norm_route,
)
from pristine.checks.definitions import PathCheck
from pristine.imports.edges import ImportEdge, SourceFile
from pristine.imports.import_cache import ImportCache
from pristine.imports.repository.graph import repository_import_graph
from pristine.imports.repository.roots import nearest_manifest_root
from pristine.imports.repository.session import session_file_stats
from pristine.reports.findings import Finding, Severity

CHECK_ID = "DEP-14"
UNREG_MSG = "APIRouter '{}' defines routes but is never registered with include_router()"
DUP_ROUTE_MSG = "duplicate FastAPI route '{} {}' (also defined in {})"
DUP_SETTINGS_MSG = "BaseSettings field '{}' is also declared in {}; consolidate env settings"
SUMMARY = "Unregistered APIRouters, duplicate FastAPI routes, mismatched /api/ fetches, and duplicate BaseSettings."


def _mount_prefixes(
    facts: dict[str, PyFacts], edges: list[ImportEdge], barrels: set[str]
) -> dict[tuple[str, str], set[str]]:
    apps = {p for p, info in facts.items() if info.mounts}
    if not apps:
        return {}
    by_line, barrel_out = defaultdict[tuple[str, int], set[str]](set), defaultdict[str, set[str]](set)
    for edge in edges:
        if edge.source in apps:
            by_line[(edge.source, edge.line)].add(edge.target)
        if edge.source in barrels:
            barrel_out[edge.source].add(edge.target)
    mounted: dict[tuple[str, str], set[str]] = defaultdict(set)
    for path, arg, prefix in ((p, a, pfx) for p, info in facts.items() for a, pfx in info.mounts):
        head, dot, tail = arg.partition(".")
        info = facts[path]
        if not dot and head in info.routers:
            mounted[(path, head)].add(prefix)
        if (imp := info.imports.get(head)) is None:
            continue
        targets = by_line.get((path, imp[0]), set())
        expanded = targets | {t for b in targets if b in barrels for t in barrel_out.get(b, set())}
        sym = tail.rsplit(".", 1)[-1] if dot else imp[1]
        for mod in expanded:
            key = sym if sym is not None and mod in facts and sym in facts[mod].routers else "*"
            mounted[(mod, key)].add(prefix)
    return mounted


def _route_findings(
    facts: dict[str, PyFacts], mounted: dict[tuple[str, str], set[str]], roots: dict[str, str], checked: set[str]
) -> tuple[list[Finding], set[str]]:
    sites: dict[tuple[str, str, str], list[tuple[str, int]]] = defaultdict(list)
    file_prefixes = {p: file_router_prefix(p) for p, info in facts.items() if info.routes}
    for path, info, (recv, method, raw, line) in ((p, i, r) for p, i in sorted(facts.items()) for r in i.routes):
        r_pfx = info.routers[recv][1] if recv in info.routers else ""
        file_pfx = file_prefixes[path]
        prefixes = (
            {file_pfx} if file_pfx is not None else (mounted.get((path, recv)) or mounted.get((path, "*")) or {""})
        )
        valid = (
            p
            for p in sorted(prefixes)
            if raw.startswith("/") or r_pfx.startswith("/") or p.startswith("/") or file_pfx is not None
        )
        for m_pfx in valid:
            sites[(roots[path], method, norm_route(m_pfx, r_pfx, raw))].append((path, line))
    findings = [
        Finding(p, ln, CHECK_ID, Severity.ERROR, DUP_ROUTE_MSG.format(m, rt, others))
        for (_, m, rt), es in sorted(sites.items())
        if len(es) > 1
        for p, ln in es
        if p in checked and (others := ", ".join(sorted({o for o, _ in es if o != p}) or [p]))
    ]
    return findings, {route for _, _, route in sites}


def _matches_backend(norm: str, backend_paths: set[str]) -> bool:
    if norm in backend_paths:
        return True
    if not norm.startswith("/api/"):
        return False
    stripped = norm.removeprefix("/api")
    return stripped in backend_paths or f"/v1{stripped}" in backend_paths


def _file_fetch_mismatches(
    source: SourceFile, backend_paths: set[str], cache: ImportCache | None, stats: FileStats
) -> list[Finding]:
    msg = "frontend fetch('{}') does not match any backend FastAPI route"
    return [
        Finding(source.path, line, CHECK_ID, Severity.WARNING, msg.format(norm))
        for norm, line in fetch_calls(source, cache, stats)
        if not _matches_backend(norm, backend_paths)
    ]


def _unregistered_routers(
    facts: dict[str, PyFacts], reg: set[str], roots: dict[str, str], checked: set[str]
) -> list[Finding]:
    static_apps = {roots[p] for p, info in facts.items() if info.has_include}
    return [
        Finding(p, ln, CHECK_ID, Severity.ERROR, UNREG_MSG.format(v))
        for p, i in sorted(facts.items())
        if p in checked
        and i.routers
        and not i.has_include
        and p not in reg
        and roots[p] in static_apps
        and file_router_prefix(p) is None
        for v, (ln, _) in sorted(i.routers.items())
        if any(r[0] == v for r in i.routes)
    ]


def _duplicate_settings(facts: dict[str, PyFacts], roots: dict[str, str], checked: set[str]) -> list[Finding]:
    by_key: dict[tuple[str, str], dict[str, tuple[int, str]]] = defaultdict(dict)
    for p, k, e in ((p, k, e) for p, i in sorted(facts.items()) for k, e in i.settings.items()):
        by_key[(roots[p], k)][p] = e
    return [
        Finding(p, ln, CHECK_ID, Severity.WARNING, DUP_SETTINGS_MSG.format(raw, o))
        for bf in by_key.values()
        if len(bf) > 1
        for p, (ln, raw) in sorted(bf.items())
        if p in checked and (o := ", ".join(x for x in sorted(bf) if x != p))
    ]


def _registered_modules(
    facts: dict[str, PyFacts], barrels: set[str], edges: list[ImportEdge]
) -> tuple[set[str], set[str]]:
    apps = {p for p, info in facts.items() if info.has_include}
    if not apps:
        return set(), set()
    reg = {e.target for e in edges if e.source in apps}

    for edge in edges:
        if edge.source in reg and edge.source in barrels:
            reg.add(edge.target)
    return reg, reg & barrels


def check_fullstack_parity(paths: list[str]) -> list[Finding]:
    if not any(p.endswith(".py") or is_script(p) for p in paths):
        return []
    checked = set(paths)
    sources, edges = repository_import_graph(paths)
    cache = open_cache()
    facts, all_barrels = python_facts(sources, cache)
    if not facts:
        if cache is not None:
            cache.save()
        return []
    reg, barrels = _registered_modules(facts, all_barrels, edges)
    roots = {p: nearest_manifest_root(p) for p in facts}
    dup_routes, backend_paths = _route_findings(facts, _mount_prefixes(facts, edges, barrels), roots, checked)
    findings = [
        *_unregistered_routers(facts, reg, roots, checked),
        *_duplicate_settings(facts, roots, checked),
        *dup_routes,
    ]
    scripts = (p for p in sources if p in checked and is_script(p)) if backend_paths else ()
    stats = session_file_stats() if cache is not None else {}
    findings.extend(f for p in scripts for f in _file_fetch_mismatches(sources[p], backend_paths, cache, stats))
    if cache is not None:
        cache.save()
    return sorted(findings, key=lambda f: (f.path, f.line, f.check_id, f.message))


CHECK = PathCheck(CHECK_ID, "Full-Stack API and Settings Parity", SUMMARY, check_fullstack_parity)
