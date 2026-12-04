import os
import re
from collections import defaultdict
from pathlib import PurePosixPath

from pristine.checks.composition.architecture.fullstack_parity.python_facts import PyFacts, analyze_python
from pristine.checks.definitions import PathCheck
from pristine.files.path_roles import is_test_path
from pristine.imports.barrels import is_pure_barrel
from pristine.imports.edges import ImportEdge
from pristine.imports.repository import nearest_manifest_root, parsed_ast, repository_import_graph
from pristine.reports.findings import Finding, Severity

CHECK_ID = "DEP-14"
SCRIPT_SUFFIXES = frozenset({".ts", ".tsx", ".js", ".jsx"})
DIRECT_PY_PREFILTER = ("APIRouter", "include_router", "BaseSettings")
ROUTE_PY_PREFILTER = (".get(", ".post(", ".put(", ".patch(", ".delete(", ".api_route(")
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


def _has_py_signal(text: str) -> bool:
    return any(t in text for t in DIRECT_PY_PREFILTER) or ("@" in text and any(t in text for t in ROUTE_PY_PREFILTER))


def _is_eligible_target(path: str) -> bool:
    is_script = not path.endswith(".d.ts") and os.path.splitext(path)[1].lower() in SCRIPT_SUFFIXES
    return (path.endswith(".py") or is_script) and not is_test_path(PurePosixPath(path))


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


def _file_router_prefix(path: str) -> str | None:
    normalized, pure = f"/{path.lstrip('/')}", PurePosixPath(path)
    if FILE_ROUTER_MARKER in normalized:
        parts = list(PurePosixPath(normalized.split(FILE_ROUTER_MARKER, 1)[1]).with_suffix("").parts)
        return _norm_route("api", *(parts[:-1] if parts and parts[-1] == "route" else parts))
    if pure.name in FILE_ROUTER_NAMES or any(part.startswith("[") and part.endswith("]") for part in pure.parts):
        return _norm_route(*pure.with_suffix("").parts)
    return None


def _route_findings(
    facts: dict[str, PyFacts], mounted: dict[tuple[str, str], set[str]], roots: dict[str, str], checked: set[str]
) -> tuple[list[Finding], set[str]]:
    sites: dict[tuple[str, str, str], list[tuple[str, int]]] = defaultdict(list)
    file_prefixes = {p: _file_router_prefix(p) for p, info in facts.items() if info.routes}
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
            sites[(roots[path], method, _norm_route(m_pfx, r_pfx, raw))].append((path, line))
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
    if "fetch" not in text or "/api/" not in text:
        return []
    has_comments = "//" in text or "/*" in text
    cleaned = (
        JS_NOISE.sub(lambda m: "\n" * m.group(1).count("\n") if isinstance(m.group(1), str) else m.group(0), text)
        if has_comments
        else text
    )
    hits = ((m.start(), m.group("lit") or m.group("tpl")) for m in FETCH_API_RE.finditer(cleaned))
    msg = "frontend fetch('{}') does not match any backend FastAPI route"
    return [
        Finding(path, cleaned.count("\n", 0, pos) + 1, CHECK_ID, Severity.WARNING, msg.format(norm))
        for pos, raw in hits
        if isinstance(raw, str) and not _matches_backend(norm := _norm_route(raw), backend_paths)
    ]


def _unregistered_routers(
    facts: dict[str, PyFacts], edges: list[ImportEdge], barrels: set[str], roots: dict[str, str], checked: set[str]
) -> list[Finding]:
    reg = {e.target for e in edges if e.source in facts and facts[e.source].has_include}
    reg.update(e.target for e in edges if e.source in barrels and e.source in reg)
    static_apps = {roots[p] for p, info in facts.items() if info.has_include}
    return [
        Finding(p, ln, CHECK_ID, Severity.ERROR, UNREG_MSG.format(v))
        for p, i in sorted(facts.items())
        if p in checked
        and i.routers
        and not i.has_include
        and p not in reg
        and roots[p] in static_apps
        and _file_router_prefix(p) is None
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


def check_fullstack_parity(paths: list[str]) -> list[Finding]:
    if not any(_is_eligible_target(p) for p in paths):
        return []
    checked = set(paths)
    sources, edges = repository_import_graph(paths)
    facts = {
        p: f
        for p, src in sources.items()
        if p.endswith(".py")
        and _has_py_signal(src.text)
        and not is_test_path(PurePosixPath(p))
        and (f := analyze_python(src.text, tree=parsed_ast(p, src.text))) is not None
    }
    if not facts:
        return []
    barrels = {p for p, src in sources.items() if p.endswith("__init__.py") and is_pure_barrel(p, src.text)}
    roots = {p: nearest_manifest_root(p) for p in facts}
    dup_routes, backend_paths = _route_findings(facts, _mount_prefixes(facts, edges, barrels), roots, checked)
    findings = [
        *_unregistered_routers(facts, edges, barrels, roots, checked),
        *_duplicate_settings(facts, roots, checked),
        *dup_routes,
    ]
    if backend_paths:
        scripts = (p for p in sorted(checked) if p in sources and os.path.splitext(p)[1].lower() in SCRIPT_SUFFIXES)
        live = (p for p in scripts if not p.endswith(".d.ts") and not is_test_path(PurePosixPath(p)))
        findings.extend(f for p in live for f in _file_fetch_mismatches(p, sources[p].text, backend_paths))
    return sorted(findings, key=lambda f: (f.path, f.line, f.check_id, f.message))


CHECK = PathCheck(CHECK_ID, "Full-Stack API and Settings Parity", SUMMARY, check_fullstack_parity)
