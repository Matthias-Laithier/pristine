import ast
import re
from collections import defaultdict
from pathlib import PurePosixPath
from typing import NamedTuple

from pristine.checks.definitions import PathCheck
from pristine.files.path_roles import is_test_path
from pristine.imports.barrels import is_pure_barrel
from pristine.imports.edges import ImportEdge
from pristine.imports.repository import repository_import_graph
from pristine.reports.findings import Finding, Severity

CHECK_ID = "DEP-14"
HTTP_METHODS = frozenset({"get", "post", "put", "patch", "delete"})
SCRIPT_SUFFIXES = frozenset({".ts", ".tsx", ".js", ".jsx"})
PARAM_RE = re.compile(r"(?:\$\{[^}]+\}|\{[^}]+\})")
JS_NOISE = re.compile(r'"(?:\\.|[^"\\\n])*"|\'(?:\\.|[^\'\\\n])*\'|`(?:\\.|[^`\\])*`|(//[^\n]*|/\*[\s\S]*?\*/)')
FETCH_API_RE = re.compile(
    r"""\bfetch\s*\(\s*(?:(['"])(?P<lit>/api/[^'"?\s]+)(?:\?[^'"]*)?\1|"""
    r"""`(?P<tpl>/api/[A-Za-z0-9_-]+(?:/(?:[A-Za-z0-9_-]+|\$\{[^}]+\}))*)(?:\?[^`]*)?`)"""
)
UNREG_MSG = "APIRouter '{}' defines routes but is never registered with include_router()"
DUP_ROUTE_MSG = "duplicate FastAPI route '{} {}' (also defined in {})"
DUP_SETTINGS_MSG = "BaseSettings field '{}' is also declared in {}; consolidate env settings"
SUMMARY = (
    "Unregistered APIRouters, duplicate FastAPI routes, mismatched /api/ fetches, and duplicate BaseSettings keys."
)


class _PyFacts(NamedTuple):
    routers: dict[str, tuple[int, str]]
    routes: list[tuple[str, str, str, int]]
    has_include: bool
    mounts: list[tuple[str, str]]
    imports: dict[str, int]
    settings: dict[str, tuple[int, str]]


def _dotted(node: ast.expr) -> str | None:
    if isinstance(node, ast.Name):
        return node.id
    return f"{p}.{node.attr}" if isinstance(node, ast.Attribute) and (p := _dotted(node.value)) is not None else None


def _kw_str(call: ast.Call, name: str) -> str:
    node = next((kw.value for kw in call.keywords if kw.arg == name), None)
    return node.value if isinstance(node, ast.Constant) and isinstance(node.value, str) else ""


def _norm_route(*parts: str) -> str:
    joined = "/".join(p.split("?", 1)[0].strip("/") for p in parts if p)
    return re.sub(r"/+", "/", f"/{PARAM_RE.sub('{}', joined)}").rstrip("/") or "/"


def _dec_routes(dec: ast.Call) -> list[tuple[str, str, str, int]]:
    if not isinstance(dec.func, ast.Attribute) or (recv := _dotted(dec.func.value)) is None:
        return []
    arg0 = dec.args[0] if dec.args else None
    raw = arg0.value if isinstance(arg0, ast.Constant) and isinstance(arg0.value, str) else _kw_str(dec, "path")
    if dec.func.attr in HTTP_METHODS:
        return [(recv, dec.func.attr.upper(), raw, dec.lineno)]
    kw = next((k.value for k in dec.keywords if k.arg == "methods"), None) if dec.func.attr == "api_route" else None
    elts = kw.elts if isinstance(kw, (ast.List, ast.Tuple, ast.Set)) else ()
    methods = (e.value.upper() for e in elts if isinstance(e, ast.Constant) and isinstance(e.value, str))
    return [(recv, m, raw, dec.lineno) for m in methods]


def _extract_settings(nodes: list[ast.AST]) -> dict[str, tuple[int, str]]:
    cls_list = [n for n in nodes if isinstance(n, ast.ClassDef)]
    s_cls = (c for c in cls_list if any((_dotted(b) or "").endswith("BaseSettings") for b in c.bases))
    fields: dict[str, tuple[int, str]] = {}
    for stmt in (s for cls in s_cls for s in cls.body if isinstance(s, ast.AnnAssign)):
        ann = stmt.annotation.value if isinstance(stmt.annotation, ast.Subscript) else stmt.annotation
        if not isinstance(stmt.target, ast.Name) or (_dotted(ann) or "").rsplit(".", 1)[-1] == "ClassVar":
            continue
        if not stmt.target.id.startswith("_") and stmt.target.id != "model_config":
            fields.setdefault(stmt.target.id.lower(), (stmt.lineno, stmt.target.id))
    return fields


def _analyze_python(text: str) -> _PyFacts | None:
    try:
        tree = ast.parse(text)
    except SyntaxError, ValueError:
        return None
    routers: dict[str, tuple[int, str]] = {}
    for stmt in (s for s in tree.body if isinstance(s, (ast.Assign, ast.AnnAssign))):
        target = stmt.targets[0] if isinstance(stmt, ast.Assign) and stmt.targets else getattr(stmt, "target", None)
        val = stmt.value
        if (
            isinstance(target, ast.Name)
            and isinstance(val, ast.Call)
            and (_dotted(val.func) or "").endswith("APIRouter")
        ):
            routers[target.id] = (stmt.lineno, _kw_str(val, "prefix"))
    nodes = list(ast.walk(tree))
    funcs = [n for n in nodes if isinstance(n, (ast.FunctionDef, ast.AsyncFunctionDef))]
    routes = [r for fn in funcs for d in fn.decorator_list if isinstance(d, ast.Call) for r in _dec_routes(d)]
    imps = {a.asname or a.name.split(".")[0]: n.lineno for n in nodes if isinstance(n, ast.Import) for a in n.names}
    froms = (n for n in nodes if isinstance(n, ast.ImportFrom))
    imps.update({a.asname or a.name: n.lineno for n in froms for a in n.names if a.name != "*"})
    inc = [n for n in nodes if isinstance(n, ast.Call) and (_dotted(n.func) or "").endswith("include_router")]
    mounts = [(t, p) for c in inc if c.args and (t := _dotted(c.args[0])) is not None and (p := _kw_str(c, "prefix"))]
    return _PyFacts(routers, routes, bool(inc), mounts, imps, _extract_settings(nodes))


def _mount_prefixes(
    facts: dict[str, _PyFacts], edges: list[ImportEdge], barrels: set[str]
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


def _route_findings(
    facts: dict[str, _PyFacts], mounted: dict[tuple[str, str], set[str]], checked: set[str]
) -> tuple[list[Finding], set[str]]:
    sites: dict[tuple[str, str], list[tuple[str, int]]] = defaultdict(list)
    for path, info, (recv, method, raw, line) in ((p, i, r) for p, i in sorted(facts.items()) for r in i.routes):
        r_pfx = info.routers[recv][1] if recv in info.routers else ""
        if not raw.startswith("/") and not r_pfx.startswith("/"):
            continue
        for m_pfx in sorted(mounted.get((path, recv)) or mounted.get((path, "*")) or {""}):
            sites[(method, _norm_route(m_pfx, r_pfx, raw))].append((path, line))
    findings = [
        Finding(p, ln, CHECK_ID, Severity.ERROR, DUP_ROUTE_MSG.format(m, rt, others))
        for (m, rt), es in sorted(sites.items())
        if len(es) > 1
        for p, ln in es
        if p in checked and (others := ", ".join(sorted({o for o, _ in es if o != p}) or [p]))
    ]
    return findings, {route for _, route in sites}


def _file_fetch_mismatches(path: str, text: str, backend_paths: set[str]) -> list[Finding]:
    cleaned = JS_NOISE.sub(lambda m: "\n" * m.group(1).count("\n") if isinstance(m.group(1), str) else m.group(0), text)
    hits = ((m.start(), m.group("lit") or m.group("tpl")) for m in FETCH_API_RE.finditer(cleaned))
    msg = "frontend fetch('{}') does not match any backend FastAPI route"
    return [
        Finding(path, cleaned.count("\n", 0, pos) + 1, CHECK_ID, Severity.WARNING, msg.format(norm))
        for pos, raw in hits
        if isinstance(raw, str) and (norm := _norm_route(raw)) not in backend_paths
    ]


def _settings_and_unreg(
    facts: dict[str, _PyFacts], edges: list[ImportEdge], barrels: set[str], checked: set[str]
) -> list[Finding]:
    reg = {e.target for e in edges if e.source in facts and facts[e.source].has_include}
    reg.update(e.target for e in edges if e.source in barrels and e.source in reg)
    mods = [(p, i) for p, i in sorted(facts.items()) if p in checked and not i.has_include and p not in reg]
    findings = [
        Finding(p, ln, CHECK_ID, Severity.ERROR, UNREG_MSG.format(v))
        for p, i in mods
        for v, (ln, _) in sorted(i.routers.items())
        if any(r[0] == v for r in i.routes)
    ]
    by_key: dict[str, dict[str, tuple[int, str]]] = defaultdict(dict)
    for p, k, e in ((p, k, e) for p, i in sorted(facts.items()) for k, e in i.settings.items()):
        by_key[k][p] = e
    findings.extend(
        Finding(p, ln, CHECK_ID, Severity.WARNING, DUP_SETTINGS_MSG.format(raw, o))
        for bf in by_key.values()
        if len(bf) > 1
        for p, (ln, raw) in sorted(bf.items())
        if p in checked and (o := ", ".join(x for x in sorted(bf) if x != p))
    )
    return findings


def check_fullstack_parity(paths: list[str]) -> list[Finding]:
    checked = set(paths)
    sources, edges = repository_import_graph(paths)
    barrels = {p for p, src in sources.items() if is_pure_barrel(p, src.text)}
    py = [p for p in sources if p.endswith(".py") and not is_test_path(PurePosixPath(p))]
    facts = {p: f for p in py if (f := _analyze_python(sources[p].text)) is not None}
    findings = _settings_and_unreg(facts, edges, barrels, checked)
    dup_routes, backend_paths = _route_findings(facts, _mount_prefixes(facts, edges, barrels), checked)
    findings.extend(dup_routes)
    if backend_paths:
        scripts = (p for p in sorted(checked) if p in sources and PurePosixPath(p).suffix.lower() in SCRIPT_SUFFIXES)
        live = (p for p in scripts if not p.endswith(".d.ts") and not is_test_path(PurePosixPath(p)))
        findings.extend(f for p in live for f in _file_fetch_mismatches(p, sources[p].text, backend_paths))
    return sorted(findings, key=lambda f: (f.path, f.line, f.check_id, f.message))


CHECK = PathCheck(CHECK_ID, "Full-Stack API and Settings Parity", SUMMARY, check_fullstack_parity)
