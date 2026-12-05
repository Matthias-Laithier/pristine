import ast
import re
import unicodedata
from collections import defaultdict
from pathlib import PurePosixPath

from pristine.checks.composition.ast_names import dotted_name as _dotted_name
from pristine.checks.definitions import PathCheck
from pristine.files.path_roles import is_test_path
from pristine.imports import repository
from pristine.imports.edges import SourceFile
from pristine.reports.findings import Finding, Severity

CHECK_ID, BASE_SETTINGS_TARGET, BOTO3_CLIENT = "DEP-10", "pydantic_settings.BaseSettings", "boto3.client"
EXEMPT_DIRS, SETTINGS_ROOTS = frozenset({"tests", "migrations", "alembic", "scripts"}), frozenset({"pydantic_settings"})
SINGLETON_FACTORIES = frozenset(
    {"sqlalchemy.create_engine", "sqlalchemy.ext.asyncio.create_async_engine", "asyncpg.create_pool", "redis.Redis"}
    | {"psycopg_pool.ConnectionPool", "psycopg_pool.AsyncConnectionPool", "pymongo.MongoClient", "redis.from_url"}
    | {"motor.motor_asyncio.AsyncIOMotorClient", "redis.ConnectionPool", "redis.asyncio.Redis", "httpx.AsyncClient"}
    | {"redis.asyncio.from_url", "httpx.Client", "aiohttp.ClientSession", "requests.Session", "openai.OpenAI"}
    | {"openai.AsyncOpenAI", "anthropic.Anthropic", "anthropic.AsyncAnthropic", "mistralai.Mistral", "boto3.Session"}
    | {BOTO3_CLIENT, "qdrant_client.QdrantClient", "qdrant_client.AsyncQdrantClient"}
)
FACTORY_ALIASES = {"redis.Redis.from_url": "redis.from_url", "redis.asyncio.Redis.from_url": "redis.asyncio.from_url"}
FACTORY_ROOTS = frozenset(n.split(".", 1)[0] for n in SINGLETON_FACTORIES)
FACTORY_LEAVES = frozenset(n.rsplit(".", 1)[-1] for n in SINGLETON_FACTORIES)
FACTORY_NAMES = tuple((name, name.rsplit(".", 1)[-1]) for name in sorted(SINGLETON_FACTORIES))
SUMMARY = "Detects heavyweight singleton resources (database engines/pools, Redis clients, HTTP client pools, AI/vector/cloud SDK clients, and pydantic-settings BaseSettings subclasses) constructed in more than one non-test Python module. Tests, migrations, alembic, scripts, and __main__.py are exempt."

type _Mod = tuple[ast.Module, dict[str, str], dict[str, str], list[ast.ClassDef]]
type _Names = frozenset[str] | set[str]
type _SiteMap = dict[tuple[str, tuple[str, bool]], dict[str, int]]
type _Ctx = tuple[dict[str, _Mod], frozenset[str], dict[str, set[str]], _SiteMap]


def _import_roots(path: str, roots: frozenset[str]) -> _Names:
    imports = repository.session_python_imports(path)
    imported = {s.module.split(".", 1)[0] for s in imports or () if s.level == 0}
    return roots if imports is None else imported & roots


def _record_import(node: ast.Import | ast.ImportFrom, bindings: dict[str, str], imported: dict[str, str]) -> None:
    if isinstance(node, ast.Import):
        roots = ((a, a.name.split(".", 1)[0]) for a in node.names)
        bindings.update((a.asname or root, a.name if a.asname is not None else root) for a, root in roots)
        return
    prefix = f"{node.module}." if node.level == 0 and node.module is not None else ""
    for a in node.names:
        if a.name != "*":
            imported[loc := a.asname or a.name] = a.name
            bindings.update({loc: f"{prefix}{a.name}"} if prefix else {})


def _parse_module(path: str, text: str) -> _Mod | None:
    if (tree := repository.parsed_ast(path, text)) is None:
        return None
    bindings, imported, classes = dict[str, str](), dict[str, str](), list[ast.ClassDef]()
    pending = tree.body[::-1]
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


def _direct_settings(el: dict[str, SourceFile], mods: dict[str, _Mod]) -> set[tuple[str, str]]:
    known: set[tuple[str, str]] = set()
    for p, src in el.items():
        if not _import_roots(p, SETTINGS_ROOTS) or "class " not in src.text:
            continue
        text = unicodedata.normalize("NFKC", src.text)
        if "pydantic_settings" not in text or "BaseSettings" not in text or (mod := _parse_module(p, src.text)) is None:
            continue
        mods[p] = mod
        pending = ((cls.name, _dotted_name(b) or "") for cls in mod[3] for b in cls.bases)
        known.update((p, n) for n, b in pending if _qualify(b, mod[1]) == BASE_SETTINGS_TARGET)
    return known


def _inherits(cls: ast.ClassDef, path: str, mod: _Mod, known: set[tuple[str, str]], ns: set[str]) -> bool:
    local = {c.name for c in mod[3]}
    bases = (_dotted_name(b) or "" for b in cls.bases)
    return any((path, b) in known if b in local else b.rsplit(".", 1)[-1] in ns or mod[2].get(b) in ns for b in bases)


def _discover_settings(el: dict[str, SourceFile], mods: dict[str, _Mod]) -> tuple[frozenset[str], dict[str, set[str]]]:
    known = _direct_settings(el, mods)
    if not known:
        return frozenset[str](), {}
    candidates = ((p, src.text) for p, src in el.items() if p not in mods and "class " in src.text)
    class_texts = {p: unicodedata.normalize("NFKC", text) for p, text in candidates}
    while True:
        ns = {n for _, n in known}
        _load_related(class_texts, el, mods, ns)
        if not (added := _inherited_settings(mods, known, ns)):
            break
        known.update(added)
    return frozenset(ns), {p: {c.name for c in mod[3] if (p, c.name) not in known} for p, mod in mods.items()}


def _inherited_settings(mods: dict[str, _Mod], known: set[tuple[str, str]], names: set[str]) -> set[tuple[str, str]]:
    classes = ((p, cls, mod) for p, mod in mods.items() for cls in mod[3])
    return {
        (p, cls.name) for p, cls, mod in classes if (p, cls.name) not in known and _inherits(cls, p, mod, known, names)
    }


def _load_related(texts: dict[str, str], el: dict[str, SourceFile], mods: dict[str, _Mod], ns: set[str]) -> None:
    matches = [p for p, text in texts.items() if any(name in text for name in ns)]
    mods.update((p, mod) for p in matches if (mod := _parse_module(p, el[p].text)) is not None)
    for p in matches:
        del texts[p]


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


def _scan(el: dict[str, SourceFile], fac: _Names, stg: _Names, ctx: _Ctx, roots: _Names | None = None) -> None:
    mods, settings, non_settings, sites = ctx
    settings_call = re.compile(rf"(?:{'|'.join(sorted(map(re.escape, settings)))})\s*(?:[()\\#]|as\b)")
    for path, src in el.items():
        if not (factories := _import_roots(path, FACTORY_ROOTS)) and not settings:
            continue
        text = unicodedata.normalize("NFKC", src.text)
        mentions_settings = any(t in text for t in settings)
        has_settings = mentions_settings and settings_call.search(text) is not None
        if not has_settings and not _factory_binding(factories, text):
            continue
        legacy_factory = any(t in text for t in fac) and any(t in text for t in FACTORY_LEAVES)
        legacy_settings = any(t in text for t in stg)
        if path not in mods and not (legacy_factory or legacy_settings):
            continue
        if (mod := mods.get(path) or _parse_module(path, src.text)) is None:
            continue
        if not mentions_settings and not _factory_binding(set(mod[1].values()), text):
            continue
        root = repository.nearest_manifest_root(path)
        if roots is None or root in roots:
            _record_calls(path, root, mod, settings, non_settings.get(path, set()), sites)


def _factory_binding(bound: _Names, text: str) -> bool:
    prefixes = tuple(f"{v}." for v in bound)
    tails = (leaf for name, leaf in FACTORY_NAMES if name.startswith(prefixes))
    return bool(bound & SINGLETON_FACTORIES) or any(t in text for t in tails)


def _record_calls(path: str, root: str, mod: _Mod, settings: frozenset[str], ns: set[str], sites: _SiteMap) -> None:
    for node in ast.walk(mod[0]):
        if isinstance(node, ast.Call) and (key := _resource_key(node, mod, settings, ns)) is not None:
            sites[(root, key)][path] = min(node.lineno, sites[(root, key)].get(path, node.lineno))


def _dup(path: str, line: int, key: tuple[str, bool], by_mod: dict[str, int]) -> Finding:
    others, how = ", ".join(o for o in sorted(by_mod) if o != path), "with @lru_cache or " if key[1] else ""
    msg = f"singleton {'settings' if key[1] else 'resource'} '{key[0]}' constructed in multiple modules (also in {others}); construct once {how}in lifespan/composition root and inject it"
    return Finding(path, line, CHECK_ID, Severity.ERROR, msg)


def check_singleton_resources(paths: list[str]) -> list[Finding]:
    if not any(p.endswith(".py") for p in paths):
        return []
    checked, (sources, _) = set(paths), repository.repository_import_graph(paths)
    python = (p for p in sources if p.endswith(".py") and p.rsplit("/", 1)[-1] != "__main__.py")
    eligible = (p for p in python if EXEMPT_DIRS.isdisjoint(p.lower().split("/")[:-1]))
    el = {p: sources[p] for p in eligible if not is_test_path(PurePosixPath(p))}
    mods, sites = dict[str, _Mod](), defaultdict[tuple[str, tuple[str, bool]], dict[str, int]](dict)
    ctx: _Ctx = (mods, *_discover_settings(el, mods), sites)
    _scan({p: el[p] for p in checked & el.keys()}, FACTORY_ROOTS, ctx[1], ctx)
    if sites and (remaining := el.keys() - checked):
        fac, stg = {n.split(".", 1)[0] for _, (n, s) in sites if not s}, {n for _, (n, s) in sites if s}
        _scan({p: el[p] for p in remaining}, fac, stg, ctx, {r for r, _ in sites})
    duplicates = (_dup(p, m[p], k, m) for (_, k), m in sites.items() if len(m) > 1 for p in m.keys() & checked)
    return sorted(duplicates, key=lambda f: (f.path, f.line, f.message))


CHECK = PathCheck(CHECK_ID, "Duplicate Singleton Resource Construction", SUMMARY, check_singleton_resources)
