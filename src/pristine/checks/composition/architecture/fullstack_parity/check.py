import re
from collections import defaultdict
from pathlib import PurePosixPath

from pristine.checks.composition.architecture.fullstack_parity.python_facts import PyFacts, analyze_python
from pristine.checks.definitions import PathCheck
from pristine.files.path_roles import is_test_path
from pristine.imports.barrels import is_pure_barrel
from pristine.imports.edges import ImportEdge
from pristine.imports.repository import nearest_manifest_root, repository_import_graph
from pristine.reports.findings import Finding, Severity

CHECK_ID = "DEP-14"
SCRIPT_SUFFIXES = frozenset({".ts", ".tsx", ".js", ".jsx"})
PARAM_RE = re.compile(r"(?:\$\{[^}]+\}|\{[^}]+\}|\[[^\]]+\])")
FILE_ROUTER_MARKER = "/routers/api/"
FILE_ROUTER_NAMES = frozenset({"route.py"})
JS_NOISE = re.compile(r'"(?:\\.|[^"\\\n])*"|\'(?:\\.|[^\'\\\n])*\'|`(?:\\.|[^`\\])*`|(//[^\n]*|/\*[\s\S]*?\*/)')
FETCH_API_RE = re.compile(
    r"""\bfetch\s*\(\s*(?:(['"])(?P<lit>/api/[^'"?\s]+)(?:\?[^'"]*)?\1|"""
    r"""`(?P<tpl>/api/[A-Za-z0-9_-]+(?:/(?:[A-Za-z0-9_-]+|\$\{[^}]+\}))*)(?:\?[^`]*)?`)"""
)
UNREG_MSG = "APIRouter '{}' defines routes but is never registered with include_router()"
DUP_ROUTE_MSG = "duplicate FastAPI route '{} {}' (also defined in {})"
DUP_SETTINGS_MSG = "BaseSettings field '{}' is also declared in {}; consolidate env settings"
SUMMARY = "Unregistered APIRouters, duplicate FastAPI routes, mismatched /api/ fetches, and duplicate BaseSettings."


def _norm_route(*parts: str) -> str:
    joined = "/".join(p.split("?", 1)[0].strip("/") for p in parts if p)
    return re.sub(r"/+", "/", f"/{PARAM_RE.sub('{}', joined)}").rstrip("/") or "/"


def _mount_prefixes(
    facts: dict[str, PyFacts], edges: list[ImportEdge], barrels: set[str]
) -> dict[tuple[str, str], set[str]]:
    by_line, barrel_out = defaultdict[tuple[str, int], set[str]](set), defaultdict[str, set[str]](set)
    for edge in edges:
        by_line[(edge.source, edge.line)].add(edge.target)
        if edge.source in barrels:
            barrel_out[edge.source].add(edge.target)
    mounted: dict[tuple[str, str], set[str]] = defaultdict(set)
    for path, arg, prefix in ((p, a, pfx) for p, info in facts.items() for a, pfx in info.mounts):
        head, info = arg.split(".", 1)[0], facts[path]
        if head in info.routers:
            mounted[(path, head)].add(prefix)
        targets = by_line.get((path, info.imports.get(head, -1)), set())
        expanded = targets | {t for b in targets if b in barrels for t in barrel_out.get(b, set())}
        for mod in expanded:
            mounted[(mod, "*")].add(prefix)
    return mounted


def _file_router_prefix(path: str) -> str | None:
    normalized = f"/{path.lstrip('/')}"
    pure = PurePosixPath(path)
    if FILE_ROUTER_MARKER in normalized:
        tail = normalized.split(FILE_ROUTER_MARKER, 1)[1]
        parts = list(PurePosixPath(tail).with_suffix("").parts)
        if parts and parts[-1] == "route":
            parts.pop()
        return _norm_route("api", *parts)
    if pure.name in FILE_ROUTER_NAMES or any(part.startswith("[") and part.endswith("]") for part in pure.parts):
        return _norm_route(*pure.with_suffix("").parts)
    return None


def _route_findings(
    facts: dict[str, PyFacts], mounted: dict[tuple[str, str], set[str]], checked: set[str]
) -> tuple[list[Finding], set[str]]:
    sites: dict[tuple[str, str, str], list[tuple[str, int]]] = defaultdict(list)
    for path, info, (recv, method, raw, line) in ((p, i, r) for p, i in sorted(facts.items()) for r in i.routes):
        r_pfx = info.routers[recv][1] if recv in info.routers else ""
        file_pfx = _file_router_prefix(path)
        if not raw.startswith("/") and not r_pfx.startswith("/") and file_pfx is None:
            continue
        prefixes = (
            {file_pfx} if file_pfx is not None else (mounted.get((path, recv)) or mounted.get((path, "*")) or {""})
        )
        for m_pfx in sorted(prefixes):
            sites[(nearest_manifest_root(path), method, _norm_route(m_pfx, r_pfx, raw))].append((path, line))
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


def _file_fetch_mismatches(path: str, text: str, backend_paths: set[str]) -> list[Finding]:
    cleaned = JS_NOISE.sub(lambda m: "\n" * m.group(1).count("\n") if isinstance(m.group(1), str) else m.group(0), text)
    hits = ((m.start(), m.group("lit") or m.group("tpl")) for m in FETCH_API_RE.finditer(cleaned))
    msg = "frontend fetch('{}') does not match any backend FastAPI route"
    return [
        Finding(path, cleaned.count("\n", 0, pos) + 1, CHECK_ID, Severity.WARNING, msg.format(norm))
        for pos, raw in hits
        if isinstance(raw, str) and not _matches_backend(norm := _norm_route(raw), backend_paths)
    ]


def _unregistered_routers(
    facts: dict[str, PyFacts], edges: list[ImportEdge], barrels: set[str], checked: set[str]
) -> list[Finding]:
    reg = {e.target for e in edges if e.source in facts and facts[e.source].has_include}
    reg.update(e.target for e in edges if e.source in barrels and e.source in reg)
    static_apps = {nearest_manifest_root(p) for p, info in facts.items() if info.has_include}
    mods = [
        (p, i)
        for p, i in sorted(facts.items())
        if p in checked
        and not i.has_include
        and p not in reg
        and _file_router_prefix(p) is None
        and nearest_manifest_root(p) in static_apps
    ]
    return [
        Finding(p, ln, CHECK_ID, Severity.ERROR, UNREG_MSG.format(v))
        for p, i in mods
        for v, (ln, _) in sorted(i.routers.items())
        if any(r[0] == v for r in i.routes)
    ]


def _duplicate_settings(facts: dict[str, PyFacts], checked: set[str]) -> list[Finding]:
    by_key: dict[tuple[str, str], dict[str, tuple[int, str]]] = defaultdict(dict)
    for p, k, e in ((p, k, e) for p, i in sorted(facts.items()) for k, e in i.settings.items()):
        by_key[(nearest_manifest_root(p), k)][p] = e
    return [
        Finding(p, ln, CHECK_ID, Severity.WARNING, DUP_SETTINGS_MSG.format(raw, o))
        for bf in by_key.values()
        if len(bf) > 1
        for p, (ln, raw) in sorted(bf.items())
        if p in checked and (o := ", ".join(x for x in sorted(bf) if x != p))
    ]


def check_fullstack_parity(paths: list[str]) -> list[Finding]:
    checked = set(paths)
    sources, edges = repository_import_graph(paths)
    barrels = {p for p, src in sources.items() if is_pure_barrel(p, src.text)}
    py = [p for p in sources if p.endswith(".py") and not is_test_path(PurePosixPath(p))]
    facts = {p: f for p in py if (f := analyze_python(sources[p].text)) is not None}
    findings = [*_unregistered_routers(facts, edges, barrels, checked), *_duplicate_settings(facts, checked)]
    dup_routes, backend_paths = _route_findings(facts, _mount_prefixes(facts, edges, barrels), checked)
    findings.extend(dup_routes)
    if backend_paths:
        scripts = (p for p in sorted(checked) if p in sources and PurePosixPath(p).suffix.lower() in SCRIPT_SUFFIXES)
        live = (p for p in scripts if not p.endswith(".d.ts") and not is_test_path(PurePosixPath(p)))
        findings.extend(f for p in live for f in _file_fetch_mismatches(p, sources[p].text, backend_paths))
    return sorted(findings, key=lambda f: (f.path, f.line, f.check_id, f.message))


CHECK = PathCheck(CHECK_ID, "Full-Stack API and Settings Parity", SUMMARY, check_fullstack_parity)
