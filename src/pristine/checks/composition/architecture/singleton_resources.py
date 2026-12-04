import ast
import unicodedata
from collections import defaultdict
from collections.abc import Collection
from pathlib import PurePosixPath

from pristine.checks.composition.ast_names import dotted_name as _dotted_name
from pristine.checks.definitions import PathCheck
from pristine.files.path_roles import is_test_path
from pristine.imports.repository import nearest_manifest_root, parsed_ast, repository_import_graph
from pristine.reports.findings import Finding, Severity

CHECK_ID, BASE_SETTINGS_TARGET, BOTO3_CLIENT = "DEP-10", "pydantic_settings.BaseSettings", "boto3.client"
EXEMPT_DIRS, BS_TOKENS = frozenset({"tests", "migrations", "alembic", "scripts"}), ("pydantic_settings", "BaseSettings")
SINGLETON_FACTORIES = frozenset(
    {"sqlalchemy.create_engine", "sqlalchemy.ext.asyncio.create_async_engine", "asyncpg.create_pool", "redis.Redis"}
    | {"psycopg_pool.ConnectionPool", "psycopg_pool.AsyncConnectionPool", "pymongo.MongoClient", "redis.from_url"}
    | {"motor.motor_asyncio.AsyncIOMotorClient", "redis.ConnectionPool", "redis.asyncio.Redis", "httpx.AsyncClient"}
    | {"redis.asyncio.from_url", "httpx.Client", "aiohttp.ClientSession", "requests.Session", "openai.OpenAI"}
    | {"openai.AsyncOpenAI", "anthropic.Anthropic", "anthropic.AsyncAnthropic", "mistralai.Mistral", "boto3.Session"}
    | {BOTO3_CLIENT, "qdrant_client.QdrantClient", "qdrant_client.AsyncQdrantClient"}
)
FACTORY_ROOTS = frozenset(n.split(".", 1)[0] for n in SINGLETON_FACTORIES)
FACTORY_LEAVES = frozenset(n.rsplit(".", 1)[-1] for n in SINGLETON_FACTORIES)
FACTORY_ALIASES = {"redis.Redis.from_url": "redis.from_url", "redis.asyncio.Redis.from_url": "redis.asyncio.from_url"}
FACTORY_TAILS = {
    p: tuple({n.rsplit(".", 1)[-1] for n in SINGLETON_FACTORIES if n.startswith(f"{p}.")})
    for n in SINGLETON_FACTORIES
    for i in range(1, n.count(".") + 1)
    for p in (".".join(n.split(".")[:i]),)
}
SUMMARY = (
    "Detects heavyweight singleton resources (database engines/pools, Redis clients, HTTP client pools, AI/vector/cloud"
    " SDK clients, and pydantic-settings BaseSettings subclasses) constructed in more than one non-test Python module."
    " Tests, migrations, alembic, scripts, and __main__.py are exempt."
)

type _Mod = tuple[ast.Module, dict[str, str], dict[str, str], list[ast.ClassDef]]
type _Info = tuple[str, str, tuple[str, ...]]
type _Tok = Collection[str]
type _SiteMap = dict[tuple[str, tuple[str, bool]], dict[str, int]]
type _Ctx = tuple[dict[str, str], dict[str, _Mod], frozenset[str], dict[str, set[str]], _SiteMap]


def _is_eligible_python_file(path: str) -> bool:
    if not path.endswith(".py") or path in {"__main__.py"} or path.endswith("/__main__.py"):
        return False
    pure = PurePosixPath(path)
    return not is_test_path(pure) and all(part.lower() not in EXEMPT_DIRS for part in pure.parts[:-1])


def _mentions(text: str, tokens: _Tok, *, every: bool = False) -> bool:
    norm = text if not tokens or text.isascii() else unicodedata.normalize("NFKC", text)
    return bool(tokens) and (all if every else any)(tok in norm for tok in tokens)


def _record_import(node: ast.Import | ast.ImportFrom, bindings: dict[str, str], imported: dict[str, str]) -> None:
    if isinstance(node, ast.Import):
        for a in node.names:
            bindings[a.asname or a.name.split(".")[0]] = a.name if a.asname is not None else a.name.split(".")[0]
        return
    prefix = f"{node.module}." if node.level == 0 and node.module is not None else ""
    for a in node.names:
        if a.name != "*":
            imported[loc := a.asname or a.name] = a.name
            bindings.update({loc: f"{prefix}{a.name}"} if prefix else {})


def _parse_module(path: str, text: str) -> _Mod | None:
    if (tree := parsed_ast(path, text)) is None:
        return None
    bindings, imported, classes = dict[str, str](), dict[str, str](), list[ast.ClassDef]()
    pending: list[ast.stmt] = list(reversed(tree.body))
    while pending:
        stmt = pending.pop()
        if isinstance(stmt, (ast.Import, ast.ImportFrom)):
            _record_import(stmt, bindings, imported)
        elif isinstance(stmt, ast.ClassDef):
            classes.append(stmt)
        kids = [c for a in ("body", "orelse", "finalbody") for c in (getattr(stmt, a, None) or ())]
        branches = getattr(stmt, "handlers", ()) or getattr(stmt, "cases", ())
        pending.extend(reversed([*kids, *(c for b in branches for c in b.body)]))
    return tree, bindings, imported, classes


def _qualify(name: str, bindings: dict[str, str]) -> str | None:
    head, dot, rest = name.partition(".")
    return None if head not in bindings else f"{bindings[head]}{dot}{rest}"


def _inherits(p: str, raw: tuple[str, ...], kn: set[tuple[str, str]], loc: set[str], imp: dict[str, str]) -> bool:
    ns = {n for _, n in kn}
    return any(
        (p, b) in kn if "." not in b and b in loc else b.rsplit(".", 1)[-1] in ns or imp.get(b) in ns for b in raw
    )


def _bases(node: ast.ClassDef) -> tuple[str, ...]:
    return tuple(x for b in node.bases if (x := _dotted_name(b)) is not None)


def _load_classes(ps: list[str], el: dict[str, str], mods: dict[str, _Mod], locs: dict[str, set[str]]) -> list[_Info]:
    found: list[_Info] = []
    for path in ps:
        if (mod := mods.get(path) or _parse_module(path, el[path])) is None:
            continue
        mods[path] = mod
        found.extend(classes := [(path, n.name, _bases(n)) for n in mod[3]])
        locs[path].update(name for _, name, _ in classes)
    return found


def _discover_settings(el: dict[str, str], mods: dict[str, _Mod]) -> tuple[frozenset[str], dict[str, set[str]]]:
    locs: dict[str, set[str]] = defaultdict(set)
    direct = [p for p, t in el.items() if _mentions(t, BS_TOKENS, every=True) and "class " in t]
    scanned, infos = set(direct), _load_classes(direct, el, mods, locs)
    known = {(p, n) for p, n, r in infos if any(_qualify(b, mods[p][1]) == BASE_SETTINGS_TARGET for b in r)}
    if not known:
        return frozenset[str](), {}
    while True:
        ns = {n for _, n in known}
        scanned.update(extra := [p for p, t in el.items() if p not in scanned and "class " in t and _mentions(t, ns)])
        infos.extend(_load_classes(extra, el, mods, locs))
        added = {(p, n) for p, n, r in infos if (p, n) not in known and _inherits(p, r, known, locs[p], mods[p][2])}
        if not added:
            break
        known.update(added)
    return frozenset(n for _, n in known), {p: {n for n in ns if (p, n) not in known} for p, ns in locs.items()}


def _resource_key(call: ast.Call, mod: _Mod, settings: frozenset[str], ns: set[str]) -> tuple[str, bool] | None:
    if (callee := _dotted_name(call.func)) is None:
        return None
    canonical = FACTORY_ALIASES.get(q, q) if (q := _qualify(callee, mod[1])) is not None else None
    if canonical == BOTO3_CLIENT:
        args = [*call.args[:1], *(kw.value for kw in call.keywords if kw.arg == "service_name")]
        svc = next((a.value for a in args if isinstance(a, ast.Constant) and isinstance(a.value, str)), None)
        return None if svc is None else (f'{BOTO3_CLIENT}("{svc}")', False)
    if canonical in SINGLETON_FACTORIES:
        return (canonical, False)
    if "." not in callee:
        return (res, True) if callee not in ns and (res := mod[2].get(callee, callee)) in settings else None
    head, _, tail = callee.rpartition(".")
    return (tail, True) if tail in settings and ((r := head.split(".")[0]) in mod[1] or r in mod[2]) else None


def _record_sites(path: str, text: str, mod: _Mod, ctx: _Ctx) -> None:
    _, _, settings, non_settings, sites = ctx
    has_fac = any(v in SINGLETON_FACTORIES or _mentions(text, FACTORY_TAILS.get(v, ())) for v in mod[1].values())
    if not has_fac and not _mentions(text, settings):
        return
    app_root, ns = nearest_manifest_root(path), non_settings.get(path, set())
    for node in ast.walk(mod[0]):
        if isinstance(node, ast.Call) and (key := _resource_key(node, mod, settings, ns)) is not None:
            sites[(app_root, key)][path] = min(node.lineno, sites[(app_root, key)].get(path, node.lineno))


def _scan(paths: _Tok, fac: _Tok, stg: _Tok, ctx: _Ctx, roots: set[str] | None = None) -> None:
    el, mods, _, _, _ = ctx
    for path in paths:
        if (text := el.get(path)) is None:
            continue
        hit = path in mods or _mentions(text, stg) or (_mentions(text, fac) and _mentions(text, FACTORY_LEAVES))
        if not hit or (roots is not None and nearest_manifest_root(path) not in roots):
            continue
        if (mod := mods.get(path) or _parse_module(path, text)) is not None:
            mods[path] = mod
            _record_sites(path, text, mod, ctx)


def _dup(path: str, line: int, key: tuple[str, bool], by_mod: dict[str, int]) -> Finding:
    others, how = ", ".join(o for o in sorted(by_mod) if o != path), "with @lru_cache or " if key[1] else ""
    advice = f"construct once {how}in lifespan/composition root and inject it"
    msg = f"singleton {'settings' if key[1] else 'resource'} '{key[0]}' constructed in multiple modules (also in {others}); {advice}"
    return Finding(path, line, CHECK_ID, Severity.ERROR, msg)


def check_singleton_resources(paths: list[str]) -> list[Finding]:
    if not any(_is_eligible_python_file(p) for p in paths):
        return []
    checked, (sources, _) = set(paths), repository_import_graph(paths)
    el = {path: src.text for path, src in sources.items() if _is_eligible_python_file(path)}
    mods, sites = dict[str, _Mod](), defaultdict[tuple[str, tuple[str, bool]], dict[str, int]](dict)
    ctx: _Ctx = (el, mods, *_discover_settings(el, mods), sites)
    _scan(checked, FACTORY_ROOTS, ctx[2], ctx)
    if not sites:
        return []
    fac, stg = {n.split(".", 1)[0] for _, (n, s) in sites if not s}, {n for _, (n, s) in sites if s}
    _scan([p for p in el if p not in checked], fac, stg, ctx, {r for r, _ in sites})
    found = [
        _dup(p, ln, k, m)
        for (_, k), m in sorted(sites.items())
        if len(m) > 1
        for p, ln in sorted(m.items())
        if p in checked
    ]
    return sorted(found, key=lambda f: (f.path, f.line, f.message))


CHECK = PathCheck(CHECK_ID, "Duplicate Singleton Resource Construction", SUMMARY, check_singleton_resources)
